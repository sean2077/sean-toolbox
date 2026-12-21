//! Unified Cross-machine Link (`link`) status projection, 2D topology grid
//! editing, validation, commands, and polling.

use crate::{
    Controller, DiscoveredHubRow, LinkGridCell, LinkPeerRow, format_bytes, model::page_index,
    with_controller, worker::Work,
};
use slint::{ModelRc, TimerMode, VecModel};
use std::time::Duration;
use toolbox_core::{
    GridCell, LinkPeerConfig, LinkRole, LinkStatus, LinkTarget, ModifierMap, UiPage,
    is_valid_address_chars, is_valid_device_id, is_valid_hub_host,
};
use toolbox_i18n::Locale;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkValidationError {
    LimitRange,
    ListenHostInvalid,
    HubAddressInvalid,
    PortsInvalid,
    DeviceIdInvalid,
}

impl LinkValidationError {
    pub(crate) fn message(self, locale: Locale) -> String {
        match (self, locale) {
            (Self::LimitRange, Locale::ZhCn) => "最大传输大小必须在 1 到 1024 MiB 之间。".into(),
            (Self::LimitRange, _) => "Maximum transfer must be between 1 and 1024 MiB.".into(),
            (Self::ListenHostInvalid, Locale::ZhCn) => {
                "监听 IP 无效，请输入合法 IP（例如 0.0.0.0）。".into()
            }
            (Self::ListenHostInvalid, _) => {
                "Enter a valid listen IP address (for example 0.0.0.0).".into()
            }
            (Self::HubAddressInvalid, Locale::ZhCn) => {
                "控制端地址无效；关闭局域网发现时必须填写主机名或 IP。".into()
            }
            (Self::HubAddressInvalid, _) => {
                "Enter a valid Hub hostname or IP (required when LAN discovery is disabled).".into()
            }
            (Self::PortsInvalid, Locale::ZhCn) => {
                "剪贴板与鼠键端口必须为 1–65535 且不能相同。".into()
            }
            (Self::PortsInvalid, _) => {
                "Clipboard and KVM ports must be distinct integers in 1..=65535.".into()
            }
            (Self::DeviceIdInvalid, Locale::ZhCn) => {
                "设备 ID 仅支持 ASCII 字母、数字、'-' 和 '_'（最长 64 字符）。".into()
            }
            (Self::DeviceIdInvalid, _) => {
                "Device ID may only contain ASCII letters, digits, '-' and '_' (max 64 chars)."
                    .into()
            }
        }
    }

    pub(crate) const fn focus_field(self) -> i32 {
        match self {
            Self::LimitRange => 1,
            _ => 0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_link_inputs(
    enabled: bool,
    role_index: i32,
    device_id: &str,
    listen_host: &str,
    hub_address: &str,
    clipboard_port: &str,
    kvm_port: &str,
    discovery_enabled: bool,
    limit: &str,
) -> Result<(), LinkValidationError> {
    let limit_valid = limit
        .trim()
        .parse::<u64>()
        .is_ok_and(|value| (1..=1024).contains(&value));
    if !limit_valid {
        return Err(LinkValidationError::LimitRange);
    }
    let dev = device_id.trim();
    if !dev.is_empty() && !is_valid_device_id(dev) {
        return Err(LinkValidationError::DeviceIdInvalid);
    }
    let cp = clipboard_port.trim().parse::<u16>().ok().filter(|&p| p > 0);
    let kp = kvm_port.trim().parse::<u16>().ok().filter(|&p| p > 0);
    if cp.is_none() || kp.is_none() || cp == kp {
        return Err(LinkValidationError::PortsInvalid);
    }
    let listen = listen_host.trim();
    let hub = hub_address.trim();
    if !is_valid_address_chars(listen) {
        return Err(LinkValidationError::ListenHostInvalid);
    }
    if !is_valid_address_chars(hub) {
        return Err(LinkValidationError::HubAddressInvalid);
    }
    if !enabled {
        return Ok(());
    }
    if role_index == 1 {
        if hub.is_empty() {
            if !discovery_enabled {
                return Err(LinkValidationError::HubAddressInvalid);
            }
        } else if !is_valid_hub_host(hub) {
            return Err(LinkValidationError::HubAddressInvalid);
        }
    } else if listen.parse::<std::net::IpAddr>().is_err() {
        return Err(LinkValidationError::ListenHostInvalid);
    }
    Ok(())
}

pub(crate) fn format_transfer_limit_mib(max_transfer_bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    max_transfer_bytes.div_ceil(MIB).clamp(1, 1024).to_string()
}

fn modifier_map_to_preset(map: ModifierMap) -> i32 {
    if map == ModifierMap::swap_ctrl_super() {
        1
    } else {
        0
    }
}

fn preset_to_modifier_map(preset: i32) -> ModifierMap {
    if preset == 1 {
        ModifierMap::swap_ctrl_super()
    } else {
        ModifierMap::identity()
    }
}

impl Controller {
    pub(crate) fn clear_link_cache(&self) {
        if self.ui().get_diagnostic_loading() {
            return;
        }
        self.ui().set_diagnostic_loading(true);
        self.send(Work::ClearLinkCache);
    }

    pub(crate) fn set_link_suspended(&self, paused: bool) {
        if self.ui().get_diagnostic_loading() || !self.state.borrow().config.link.enabled {
            return;
        }
        self.ui().set_diagnostic_loading(true);
        self.send(Work::SetLinkSuspended(LinkTarget::All, paused));
    }

    pub(crate) fn switch_link_kvm(&self, target: String) {
        if self.ui().get_diagnostic_loading() || !self.state.borrow().config.link.enabled {
            return;
        }
        self.ui().set_diagnostic_loading(true);
        self.send(Work::SwitchLinkKvm(target));
    }

    pub(crate) fn use_discovered_hub(&self, address: String) {
        self.ui().set_setting_link_hub_address(address.into());
        self.settings_changed();
    }

    pub(crate) fn sync_link_topology_draft(&self) {
        let peers = self.state.borrow().config.link.topology.peers.clone();
        {
            let mut st = self.state.borrow_mut();
            st.link_peers_draft = peers;
            st.link_selected_peer = if st.link_peers_draft.is_empty() {
                None
            } else {
                Some(0)
            };
        }
        self.refresh_link_topology_ui();
    }

    pub(crate) fn refresh_link_topology_ui(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        let hub_cell = state.config.link.topology.hub_cell;
        let hub_label = if state.config.link.device_name.trim().is_empty() {
            state
                .link_status
                .as_ref()
                .map(|s| s.device_name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Hub".into())
        } else {
            state.config.link.device_name.clone()
        };
        let hub_id = state
            .link_status
            .as_ref()
            .map(|s| s.device_id.as_str())
            .unwrap_or("");
        let active_device = state
            .link_status
            .as_ref()
            .map(|s| s.kvm.active_device.as_str())
            .unwrap_or(hub_id);
        let online_set: std::collections::HashSet<&str> = state
            .link_status
            .as_ref()
            .map(|s| {
                s.peers
                    .iter()
                    .filter(|p| p.kvm_connected || p.clipboard_connected)
                    .map(|p| p.device_id.as_str())
                    .collect()
            })
            .unwrap_or_default();

        let selected_idx = state.link_selected_peer;
        let mut cells = Vec::with_capacity(25);
        for y in 0..5 {
            for x in 0..5 {
                let cell = GridCell::new(x, y);
                if cell == hub_cell {
                    cells.push(LinkGridCell {
                        x,
                        y,
                        occupied: true,
                        is_hub: true,
                        device_id: hub_id.into(),
                        label: hub_label.clone().into(),
                        online: true,
                        active: active_device == hub_id || active_device.is_empty(),
                        selected: false,
                    });
                } else if let Some((idx, peer)) = state
                    .link_peers_draft
                    .iter()
                    .enumerate()
                    .find(|(_, p)| p.cell == cell)
                {
                    let label = if peer.device_name.trim().is_empty() {
                        peer.device_id.clone()
                    } else {
                        peer.device_name.clone()
                    };
                    cells.push(LinkGridCell {
                        x,
                        y,
                        occupied: true,
                        is_hub: false,
                        device_id: peer.device_id.clone().into(),
                        label: label.into(),
                        online: online_set.contains(peer.device_id.as_str()),
                        active: active_device == peer.device_id,
                        selected: selected_idx == Some(idx),
                    });
                } else {
                    cells.push(LinkGridCell {
                        x,
                        y,
                        occupied: false,
                        is_hub: false,
                        device_id: "".into(),
                        label: "".into(),
                        online: false,
                        active: false,
                        selected: false,
                    });
                }
            }
        }
        ui.set_link_grid_cells(ModelRc::new(VecModel::from(cells)));

        if let Some(peer) = selected_idx.and_then(|i| state.link_peers_draft.get(i)) {
            ui.set_link_has_selected_peer(true);
            ui.set_link_peer_device_id(peer.device_id.clone().into());
            ui.set_link_peer_device_name(peer.device_name.clone().into());
            ui.set_link_peer_kvm_enabled(peer.kvm_enabled);
            ui.set_link_peer_clipboard_enabled(peer.clipboard_enabled);
            ui.set_link_peer_edge_monitor(peer.edge_monitor.clone().unwrap_or_default().into());
            ui.set_link_peer_switch_hotkey(peer.switch_hotkey.clone().into());
            ui.set_link_peer_modifier_preset(modifier_map_to_preset(peer.modifier_map));
        } else {
            ui.set_link_has_selected_peer(false);
        }
    }

    pub(crate) fn link_grid_cell_clicked(&self, x: i32, y: i32) {
        let target = GridCell::new(x, y);
        let mut changed = false;
        {
            let mut state = self.state.borrow_mut();
            if target == state.config.link.topology.hub_cell {
                return;
            }
            if let Some(idx) = state.link_peers_draft.iter().position(|p| p.cell == target) {
                state.link_selected_peer = Some(idx);
            } else {
                let mut n = state.link_peers_draft.len() + 1;
                let id = loop {
                    let candidate = format!("peer-{n}");
                    if !state
                        .link_peers_draft
                        .iter()
                        .any(|p| p.device_id.eq_ignore_ascii_case(&candidate))
                    {
                        break candidate;
                    }
                    n += 1;
                };
                state.link_peers_draft.push(LinkPeerConfig {
                    device_id: id.clone(),
                    device_name: id,
                    cell: target,
                    ..Default::default()
                });
                state.link_selected_peer = Some(state.link_peers_draft.len() - 1);
                changed = true;
            }
        }
        self.refresh_link_topology_ui();
        if changed {
            self.settings_changed();
        }
    }

    pub(crate) fn link_peer_edited(&self) {
        let ui = self.ui();
        {
            let mut state = self.state.borrow_mut();
            if let Some(idx) = state.link_selected_peer
                && let Some(peer) = state.link_peers_draft.get_mut(idx)
            {
                peer.device_id = ui.get_link_peer_device_id().trim().to_owned();
                peer.device_name = ui.get_link_peer_device_name().trim().to_owned();
                peer.kvm_enabled = ui.get_link_peer_kvm_enabled();
                peer.clipboard_enabled = ui.get_link_peer_clipboard_enabled();
                let mon = ui.get_link_peer_edge_monitor().trim().to_owned();
                peer.edge_monitor = (!mon.is_empty()).then_some(mon);
                peer.switch_hotkey = ui.get_link_peer_switch_hotkey().trim().to_owned();
                peer.modifier_map = preset_to_modifier_map(ui.get_link_peer_modifier_preset());
            }
        }
        self.refresh_link_topology_ui();
        self.settings_changed();
    }

    pub(crate) fn link_move_selected_peer(&self, dx: i32, dy: i32) {
        let moved = {
            let mut state = self.state.borrow_mut();
            let hub_cell = state.config.link.topology.hub_cell;
            let Some(idx) = state.link_selected_peer else {
                return;
            };
            let Some(cur) = state.link_peers_draft.get(idx).map(|p| p.cell) else {
                return;
            };
            let next = GridCell::new((cur.x + dx).clamp(0, 4), (cur.y + dy).clamp(0, 4));
            let occupied = next == hub_cell
                || state
                    .link_peers_draft
                    .iter()
                    .enumerate()
                    .any(|(i, p)| i != idx && p.cell == next);
            if !occupied {
                state.link_peers_draft[idx].cell = next;
                true
            } else {
                false
            }
        };
        if moved {
            self.refresh_link_topology_ui();
            self.settings_changed();
        }
    }

    pub(crate) fn link_remove_selected_peer(&self) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(idx) = state.link_selected_peer
                && idx < state.link_peers_draft.len()
            {
                state.link_peers_draft.remove(idx);
                state.link_selected_peer = if state.link_peers_draft.is_empty() {
                    None
                } else {
                    Some(idx.min(state.link_peers_draft.len() - 1))
                };
            }
        }
        self.refresh_link_topology_ui();
        self.settings_changed();
    }

    pub(crate) fn receive_link_status(&self, status: LinkStatus) {
        {
            let mut state = self.state.borrow_mut();
            state.link_checked = true;
            state.link_status = Some(status);
        }
        self.sync_link_status();
        self.refresh_link_topology_ui();
        self.schedule_link_poll();
    }

    pub(crate) fn clear_link_status(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.link_checked = true;
            state.link_status = None;
        }
        self.sync_link_status();
        self.refresh_link_topology_ui();
        self.schedule_link_poll();
    }

    pub(crate) fn sync_link_status(&self) {
        let ui = self.ui();
        let locale = self.locale();
        let state = self.state.borrow();
        let enabled = state.config.link.enabled;
        ui.set_link_enabled(enabled);
        ui.set_link_loaded(state.link_checked);
        let role_label = |role: &str| match (role, locale) {
            ("client", Locale::ZhCn) => "被控端（Client）",
            ("client", _) => "Client (controlled)",
            (_, Locale::ZhCn) => "控制端（Hub）",
            (_, _) => "Hub (controller)",
        };
        if let Some(status) = &state.link_status {
            let connected_count = status
                .peers
                .iter()
                .filter(|p| p.kvm_connected || p.clipboard_connected)
                .count();
            ui.set_link_connected(connected_count > 0);
            ui.set_link_role_label(role_label(&status.role).into());
            ui.set_link_key_present(status.key_present);
            ui.set_link_kvm_backend(status.kvm.backend.clone().into());
            ui.set_link_kvm_active_device(status.kvm.active_device.clone().into());
            ui.set_link_kvm_elevated(status.kvm.elevated_service);
            ui.set_link_kvm_permission_hint(
                status
                    .kvm
                    .permission_hint
                    .clone()
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_link_suspended(status.clipboard.suspended || status.kvm.suspended);
            ui.set_link_suspend_reason(
                status
                    .kvm
                    .suspended_by
                    .clone()
                    .or_else(|| status.clipboard.suspended_by.clone())
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_link_last_sent(
                status
                    .clipboard
                    .last_sent
                    .clone()
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_link_last_received(
                status
                    .clipboard
                    .last_received
                    .clone()
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_link_sent_count(status.clipboard.sent_count.to_string().into());
            ui.set_link_received_count(status.clipboard.received_count.to_string().into());
            ui.set_link_transfer_active(status.clipboard.transfer.is_some());
            ui.set_link_transfer_receiving(status.clipboard.transfer.is_some_and(|t| t.receiving));
            ui.set_link_transfer_progress(
                status
                    .clipboard
                    .transfer
                    .map(|t| {
                        let percent = (u128::from(t.done) * 100)
                            .checked_div(u128::from(t.total))
                            .unwrap_or(100) as u64;
                        format!(
                            "{percent}% · {} / {}",
                            format_bytes(t.done),
                            format_bytes(t.total)
                        )
                    })
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_link_cache_size(format_bytes(status.clipboard.cache_bytes).into());
            ui.set_link_status_error(status.last_error.clone().unwrap_or_default().into());

            let peer_rows: Vec<LinkPeerRow> = status
                .peers
                .iter()
                .map(|p| {
                    let rtt = p.rtt_ms.map(|ms| format!(" · {ms} ms")).unwrap_or_default();
                    let os =
                        p.os.as_deref()
                            .map(|o| format!(" ({o})"))
                            .unwrap_or_default();
                    LinkPeerRow {
                        device_id: p.device_id.clone().into(),
                        device_name: format!("{}{os}", p.device_name).into(),
                        status_text: format!(
                            "KVM: {} · Clip: {}{rtt}",
                            if p.kvm_connected { "✓" } else { "—" },
                            if p.clipboard_connected { "✓" } else { "—" },
                        )
                        .into(),
                        kvm_online: p.kvm_connected,
                        clipboard_online: p.clipboard_connected,
                    }
                })
                .collect();
            ui.set_link_peers(ModelRc::new(VecModel::from(peer_rows)));

            let hubs: Vec<DiscoveredHubRow> = status
                .discovered_hubs
                .iter()
                .map(|h| DiscoveredHubRow {
                    device_id: h.device_id.clone().into(),
                    device_name: h.device_name.clone().into(),
                    address: h.ip.clone().into(),
                })
                .collect();
            ui.set_link_discovered_hubs(ModelRc::new(VecModel::from(hubs)));
        } else {
            ui.set_link_connected(false);
            ui.set_link_role_label(
                role_label(match state.config.link.role {
                    LinkRole::Client => "client",
                    LinkRole::Hub => "hub",
                })
                .into(),
            );
            ui.set_link_key_present(false);
            ui.set_link_kvm_backend("".into());
            ui.set_link_kvm_active_device("".into());
            ui.set_link_kvm_elevated(false);
            ui.set_link_kvm_permission_hint("".into());
            ui.set_link_suspended(false);
            ui.set_link_suspend_reason("".into());
            ui.set_link_last_sent("".into());
            ui.set_link_last_received("".into());
            ui.set_link_sent_count("0".into());
            ui.set_link_received_count("0".into());
            ui.set_link_transfer_active(false);
            ui.set_link_transfer_receiving(false);
            ui.set_link_transfer_progress("".into());
            ui.set_link_cache_size("0 KB".into());
            ui.set_link_status_error("".into());
            ui.set_link_peers(ModelRc::new(VecModel::from(Vec::<LinkPeerRow>::new())));
            ui.set_link_discovered_hubs(ModelRc::new(VecModel::from(
                Vec::<DiscoveredHubRow>::new(),
            )));
        }
    }

    pub(crate) fn schedule_link_poll(&self) {
        self.link_timer.stop();
        let state = self.state.borrow();
        if !state.visible
            || !state.config.link.enabled
            || self.ui().get_page() != page_index(UiPage::Link)
        {
            return;
        }
        let transferring = state
            .link_status
            .as_ref()
            .is_some_and(|status| status.clipboard.transfer.is_some());
        self.link_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(if transferring { 1 } else { 4 }),
            || {
                with_controller(|controller| {
                    controller.refresh_status();
                    controller.schedule_link_poll();
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_validation_enforces_ports_limits_and_role_hosts() {
        assert_eq!(
            validate_link_inputs(
                true, 0, "u26", "0.0.0.0", "", "24802", "24803", true, "1024"
            ),
            Ok(())
        );
        assert_eq!(
            validate_link_inputs(
                true, 0, "u26", "0.0.0.0", "", "24802", "24802", true, "1024"
            ),
            Err(LinkValidationError::PortsInvalid)
        );
        assert_eq!(
            validate_link_inputs(true, 0, "u26", "bad-ip", "", "24802", "24803", true, "1024"),
            Err(LinkValidationError::ListenHostInvalid)
        );
        assert_eq!(
            validate_link_inputs(
                true, 1, "w11", "0.0.0.0", "", "24802", "24803", false, "1024"
            ),
            Err(LinkValidationError::HubAddressInvalid)
        );
        assert_eq!(
            validate_link_inputs(
                true, 1, "w11", "0.0.0.0", "", "24802", "24803", true, "1024"
            ),
            Ok(())
        );
        assert_eq!(
            validate_link_inputs(
                true,
                1,
                "../bad",
                "0.0.0.0",
                "192.168.1.2",
                "24802",
                "24803",
                true,
                "1024"
            ),
            Err(LinkValidationError::DeviceIdInvalid)
        );
    }
}
