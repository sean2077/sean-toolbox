//! Cross-machine clipboard status projection, validation, commands and polling.
use crate::{Controller, format_bytes, model::page_index, with_controller, worker::Work};
use slint::TimerMode;
use std::{net::SocketAddr, time::Duration};
use toolbox_core::{
    ClipboardRole, ClipboardStatus, UiPage, is_valid_clipboard_address_chars, is_valid_peer_address,
};
use toolbox_i18n::{Message, messages};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipboardValidationError {
    LimitRange,
    ListenInvalid,
    PeerInvalid,
}

impl ClipboardValidationError {
    pub(crate) fn message(self) -> Message {
        match self {
            Self::LimitRange => messages::clipboard_limit_range(),
            Self::ListenInvalid => messages::clipboard_listen_invalid(),
            Self::PeerInvalid => messages::clipboard_peer_invalid(),
        }
    }

    /// Field index understood by `ClipboardSettingsCard.focus-field`:
    /// `0` = address (listen/peer), `1` = max transfer limit.
    pub(crate) const fn focus_field(self) -> i32 {
        match self {
            Self::ListenInvalid | Self::PeerInvalid => 0,
            Self::LimitRange => 1,
        }
    }
}

/// Validate clipboard inputs with exact parity to `toolbox_core::Config::check`.
pub(crate) fn validate_clipboard_inputs(
    enabled: bool,
    role_index: i32,
    listen: &str,
    peer: &str,
    limit: &str,
) -> Result<(), ClipboardValidationError> {
    let limit_valid = limit
        .trim()
        .parse::<u64>()
        .is_ok_and(|value| (1..=1024).contains(&value));
    if !limit_valid {
        return Err(ClipboardValidationError::LimitRange);
    }
    let listen = listen.trim();
    let peer = peer.trim();
    if !is_valid_clipboard_address_chars(listen) {
        return Err(ClipboardValidationError::ListenInvalid);
    }
    if !is_valid_clipboard_address_chars(peer) {
        return Err(ClipboardValidationError::PeerInvalid);
    }
    if !enabled {
        return Ok(());
    }
    if role_index == 1 {
        if !is_valid_peer_address(peer) {
            return Err(ClipboardValidationError::PeerInvalid);
        }
    } else if listen.parse::<SocketAddr>().is_err() {
        return Err(ClipboardValidationError::ListenInvalid);
    }
    Ok(())
}

/// Convert `max_transfer_bytes` into a valid `1..=1024` MiB UI display string
/// so sub-1 MiB values allowed by `Config::check` never truncate to `"0"` and
/// block unrelated settings saves.
pub(crate) fn format_transfer_limit_mib(max_transfer_bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    max_transfer_bytes.div_ceil(MIB).clamp(1, 1024).to_string()
}

impl Controller {
    pub(crate) fn clear_clipboard_cache(&self) {
        if self.ui().get_diagnostic_loading() {
            return;
        }
        self.ui().set_diagnostic_loading(true);
        self.send(Work::ClearClipboardCache);
    }

    pub(crate) fn set_clipboard_suspended(&self, paused: bool) {
        if self.ui().get_diagnostic_loading() || !self.state.borrow().config.clipboard.enabled {
            return;
        }
        self.ui().set_diagnostic_loading(true);
        self.send(Work::SetClipboardSuspended(paused));
    }

    pub(crate) fn receive_clipboard_status(&self, status: ClipboardStatus) {
        {
            let mut state = self.state.borrow_mut();
            state.clipboard_checked = true;
            state.clipboard_status = Some(status);
        }
        self.sync_clipboard_status();
        self.schedule_clipboard_poll();
    }

    pub(crate) fn clear_clipboard_status(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.clipboard_checked = true;
            state.clipboard_status = None;
        }
        self.sync_clipboard_status();
        self.schedule_clipboard_poll();
    }

    pub(crate) fn sync_clipboard_status(&self) {
        let ui = self.ui();
        let locale = self.locale();
        let state = self.state.borrow();
        let enabled = state.config.clipboard.enabled;
        ui.set_clipboard_enabled(enabled);
        ui.set_clipboard_loaded(state.clipboard_checked);
        if let Some(status) = &state.clipboard_status {
            ui.set_clipboard_connected(status.connected);
            ui.set_clipboard_role_label(
                match status.role.as_str() {
                    "connect" => messages::clipboard_role_connect(),
                    _ => messages::clipboard_role_listen(),
                }
                .render(locale)
                .into(),
            );
            ui.set_clipboard_peer_label(
                if status.peer.is_empty() {
                    messages::clipboard_no_peer().render(locale)
                } else {
                    status.peer.clone()
                }
                .into(),
            );
            ui.set_clipboard_last_sent(status.last_sent.clone().unwrap_or_default().into());
            ui.set_clipboard_last_received(status.last_received.clone().unwrap_or_default().into());
            ui.set_clipboard_sent_count(status.sent_count.to_string().into());
            ui.set_clipboard_received_count(status.received_count.to_string().into());
            ui.set_clipboard_transfer_active(status.transfer.is_some());
            ui.set_clipboard_transfer_receiving(status.transfer.is_some_and(|t| t.receiving));
            ui.set_clipboard_transfer_progress(
                status
                    .transfer
                    .map(|transfer| {
                        let percent = (u128::from(transfer.done) * 100)
                            .checked_div(u128::from(transfer.total))
                            .unwrap_or(100) as u64;
                        format!(
                            "{percent}% · {} / {}",
                            format_bytes(transfer.done),
                            format_bytes(transfer.total)
                        )
                    })
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_clipboard_cache_size(format_bytes(status.cache_bytes).into());
            ui.set_clipboard_status_error(status.last_error.clone().unwrap_or_default().into());
            ui.set_clipboard_suspended(status.suspended);
            ui.set_clipboard_suspend_reason(status.suspended_by.clone().unwrap_or_default().into());
        } else {
            ui.set_clipboard_connected(false);
            ui.set_clipboard_role_label(
                match state.config.clipboard.role {
                    ClipboardRole::Connect => messages::clipboard_role_connect(),
                    ClipboardRole::Listen => messages::clipboard_role_listen(),
                }
                .render(locale)
                .into(),
            );
            ui.set_clipboard_peer_label(
                if !enabled {
                    messages::clipboard_disabled_hint().render(locale)
                } else {
                    messages::clipboard_no_peer().render(locale)
                }
                .into(),
            );
            ui.set_clipboard_last_sent("".into());
            ui.set_clipboard_last_received("".into());
            ui.set_clipboard_sent_count("0".into());
            ui.set_clipboard_received_count("0".into());
            ui.set_clipboard_transfer_active(false);
            ui.set_clipboard_transfer_receiving(false);
            ui.set_clipboard_transfer_progress("".into());
            ui.set_clipboard_cache_size("0 KB".into());
            ui.set_clipboard_status_error("".into());
            ui.set_clipboard_suspended(false);
            ui.set_clipboard_suspend_reason("".into());
        }
    }

    pub(crate) fn schedule_clipboard_poll(&self) {
        self.clipboard_timer.stop();
        let state = self.state.borrow();
        if !state.visible
            || !state.config.clipboard.enabled
            || self.ui().get_page() != page_index(UiPage::Clipboard)
        {
            return;
        }
        let transferring = state
            .clipboard_status
            .as_ref()
            .is_some_and(|status| status.transfer.is_some());
        self.clipboard_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(if transferring { 1 } else { 5 }),
            || {
                with_controller(|controller| {
                    controller.refresh_status();
                    controller.schedule_clipboard_poll();
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::Event;
    use toolbox_core::{ClipboardTransfer, Config, HostStatus, Response};

    #[test]
    fn clipboard_validation_matches_config_check_and_handles_sub_mib_limits() {
        assert_eq!(format_transfer_limit_mib(1), "1");
        assert_eq!(format_transfer_limit_mib(512 * 1024), "1");
        assert_eq!(format_transfer_limit_mib(1024 * 1024), "1");
        assert_eq!(format_transfer_limit_mib(1024 * 1024 * 1024), "1024");

        assert_eq!(
            validate_clipboard_inputs(true, 0, "0.0.0.0:24802", "", "1024"),
            Ok(())
        );
        assert_eq!(
            validate_clipboard_inputs(true, 0, "localhost:24802", "", "1024"),
            Err(ClipboardValidationError::ListenInvalid)
        );
        assert_eq!(
            validate_clipboard_inputs(true, 0, "0.0.0.0:99999", "", "1024"),
            Err(ClipboardValidationError::ListenInvalid)
        );
        assert_eq!(
            validate_clipboard_inputs(true, 1, "", "my-peer:24802", "1024"),
            Ok(())
        );
        assert_eq!(
            validate_clipboard_inputs(true, 1, "", "no-port", "1024"),
            Err(ClipboardValidationError::PeerInvalid)
        );
        assert_eq!(
            validate_clipboard_inputs(false, 0, "invalid", "", "1"),
            Ok(())
        );
        assert_eq!(
            validate_clipboard_inputs(false, 0, "0.0.0.0:24802", "", "0"),
            Err(ClipboardValidationError::LimitRange)
        );
        assert_eq!(
            validate_clipboard_inputs(false, 0, "0.0.0.0:24802", "", "1025"),
            Err(ClipboardValidationError::LimitRange)
        );
    }

    #[test]
    fn disabled_clipboard_status_clears_stale_connected_state_and_localizes_labels() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            controller.state.borrow_mut().config.clipboard.enabled = true;
            controller.receive_clipboard_status(ClipboardStatus {
                enabled: true,
                role: "connect".into(),
                connected: true,
                peer: "192.168.1.10:24802".into(),
                last_sent: Some("text".into()),
                last_received: Some("image".into()),
                sent_count: 5,
                received_count: 3,
                transfer: Some(ClipboardTransfer {
                    receiving: true,
                    done: 512 * 1024,
                    total: 1024 * 1024,
                }),
                cache_bytes: 2 * 1024 * 1024,
                last_error: Some("transient error".into()),
                suspended: true,
                suspended_by: Some("manual".into()),
            });
            assert!(ui.get_clipboard_loaded());
            assert!(ui.get_clipboard_connected());
            assert_eq!(ui.get_clipboard_role_label(), "连接（客户端）");

            // Language preview updates clipboard labels immediately.
            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(ui.get_clipboard_role_label(), "Connect (client)");

            // Disabling clipboard returns `clipboard: None` from the host; stale
            // connected/transfer/error/cache fields must clear and loaded stays true.
            controller.state.borrow_mut().config.clipboard.enabled = false;
            controller.handle(Event::Status(Ok(Response {
                ok: true,
                status: Some(HostStatus::default()),
                clipboard: None,
                ..Response::default()
            })));
            assert!(ui.get_clipboard_loaded());
            assert!(!ui.get_clipboard_enabled());
            assert!(!ui.get_clipboard_connected());
            assert!(!ui.get_clipboard_transfer_active());
            assert!(!ui.get_clipboard_suspended());
            assert_eq!(ui.get_clipboard_status_error(), "");
            assert_eq!(ui.get_clipboard_cache_size(), "0 KB");
            assert_eq!(
                ui.get_clipboard_peer_label(),
                "Cross-machine clipboard is turned off."
            );

            // Manual suspend is ignored when disabled; clear cache still dispatches.
            controller.set_clipboard_suspended(true);
            assert!(receive.try_recv().is_err());
            controller.clear_clipboard_cache();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ClearClipboardCache
            ));
        });
    }

    #[test]
    fn sub_mib_clipboard_limit_from_config_does_not_block_unrelated_settings_save() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            let mut config = Config::default();
            config.clipboard.max_transfer_bytes = 512 * 1024;
            controller.state.borrow_mut().config = config;
            controller.sync_settings();
            assert_eq!(ui.get_setting_clipboard_limit(), "1");
            ui.set_setting_theme(2);
            controller.settings_changed();
            controller.save_settings();
            let Work::Save { config: saved, .. } = receive.try_recv().unwrap() else {
                panic!("expected settings save");
            };
            assert_eq!(
                saved.clipboard.max_transfer_bytes,
                512 * 1024,
                "untouched sub-1 MiB byte limit must be preserved"
            );

            // Explicitly editing the field updates max_transfer_bytes.
            ui.set_saving(false);
            ui.set_setting_clipboard_limit("2".into());
            controller.settings_changed();
            controller.save_settings();
            let Work::Save { config: saved, .. } = receive.try_recv().unwrap() else {
                panic!("expected settings save");
            };
            assert_eq!(saved.clipboard.max_transfer_bytes, 2 * 1024 * 1024);
        });
    }

    #[test]
    fn clipboard_input_validation_matches_core_peer_and_disabled_address_rules() {
        for bad_peer in [
            "",
            "host",
            "host:",
            "host:0",
            "host:99999",
            "host:abc",
            ":24802",
            "bad host:24802",
            "[not-ipv6]:24802",
            "[::1]:0",
        ] {
            assert_eq!(
                validate_clipboard_inputs(true, 1, "0.0.0.0:24802", bad_peer, "64"),
                Err(ClipboardValidationError::PeerInvalid),
                "expected PeerInvalid for {bad_peer:?}"
            );
        }
        for good_peer in ["192.168.1.10:24802", "peer.local:24802", "[::1]:24802"] {
            assert_eq!(
                validate_clipboard_inputs(true, 1, "0.0.0.0:24802", good_peer, "64"),
                Ok(()),
                "expected Ok for {good_peer:?}"
            );
        }
        // Even when disabled, >512 bytes or embedded control characters fail just like Config::check.
        let too_long = "a".repeat(513);
        assert_eq!(
            validate_clipboard_inputs(false, 0, &too_long, "", "64"),
            Err(ClipboardValidationError::ListenInvalid)
        );
        assert_eq!(
            validate_clipboard_inputs(false, 0, "0.0.0.0:24802", &too_long, "64"),
            Err(ClipboardValidationError::PeerInvalid)
        );
        assert_eq!(
            validate_clipboard_inputs(false, 0, "0.0.0.0:\x0724802", "", "64"),
            Err(ClipboardValidationError::ListenInvalid)
        );
        assert_eq!(
            validate_clipboard_inputs(false, 1, "0.0.0.0:24802", "host:\n24802", "64"),
            Err(ClipboardValidationError::PeerInvalid)
        );
    }
}
