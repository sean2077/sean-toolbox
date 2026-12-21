//! Pure deterministic KVM routing state machine.
//!
//! Invariant: whenever control leaves a remote peer (normal edge crossing,
//! hotkey switch, emergency release, peer disconnect, or suspension), every
//! pressed key and mouse button tracked for that peer is cleared and a
//! `ReleaseAll` + `Leave` sequence is emitted before relinquishing capture.

use crate::hid::{
    MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_SUPER, modifier_bit, parse_hid_hotkey, remap_hid_key,
};
use crate::protocol::{DisplayRect, Edge, KvmMessage, MouseButton};
use crate::topology::{GridTopology, norm_q16_to_position, primary_display_center};
use std::collections::{HashMap, HashSet};
use toolbox_core::{LinkKvmConfig, LinkTopologyConfig, ModifierMap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouterAction {
    /// Send a KVM protocol message to the specified remote peer `device_id`.
    SendToPeer {
        device_id: String,
        message: KvmMessage,
    },
    /// Release Hub input capture and place the local cursor at `(x, y)`.
    ReleaseLocalCapture { x: i32, y: i32 },
    /// Begin Hub input capture (used when jumping to a peer via hotkey/CLI).
    BeginLocalCapture,
}

#[derive(Debug)]
pub struct HubRouter {
    topology: GridTopology,
    local_displays: Vec<DisplayRect>,
    peer_displays: HashMap<String, Vec<DisplayRect>>,
    online_peers: HashSet<String>,
    active_peer: Option<String>,
    locked_to_screen: bool,
    suspended: bool,
    wake_on_enter: bool,
    seq: u32,
    /// Keys currently held down on the active remote peer (post-remap).
    remote_pressed_keys: HashSet<(u8, u16)>,
    /// Mouse button bitmask currently held down on the active remote peer.
    remote_pressed_buttons: u8,
    /// Physical modifier bitmask currently held on the Hub keyboard while captured.
    captured_modifiers: u8,
    lock_hotkey: Option<(u8, u16)>,
    cycle_hotkey: Option<(u8, u16)>,
    emergency_hotkey: Option<(u8, u16)>,
    peer_hotkeys: HashMap<(u8, u16), String>,
}

impl HubRouter {
    pub fn new(
        hub_id: impl Into<String>,
        topology_cfg: &LinkTopologyConfig,
        kvm_cfg: &LinkKvmConfig,
        local_displays: Vec<DisplayRect>,
    ) -> Self {
        let mut peer_hotkeys = HashMap::new();
        for p in &topology_cfg.peers {
            if let Some(hk) = parse_hid_hotkey(&p.switch_hotkey) {
                peer_hotkeys.insert(hk, p.device_id.clone());
            }
        }
        Self {
            topology: GridTopology::from_config(hub_id, topology_cfg),
            local_displays,
            peer_displays: HashMap::new(),
            online_peers: HashSet::new(),
            active_peer: None,
            locked_to_screen: false,
            suspended: false,
            wake_on_enter: kvm_cfg.wake_on_enter,
            seq: 0,
            remote_pressed_keys: HashSet::new(),
            remote_pressed_buttons: 0,
            captured_modifiers: 0,
            lock_hotkey: parse_hid_hotkey(&kvm_cfg.hotkeys.lock_to_screen),
            cycle_hotkey: parse_hid_hotkey(&kvm_cfg.hotkeys.cycle_screen),
            emergency_hotkey: parse_hid_hotkey(&kvm_cfg.hotkeys.emergency_release),
            peer_hotkeys,
        }
    }

    pub fn active_device(&self) -> &str {
        self.active_peer
            .as_deref()
            .unwrap_or_else(|| self.topology.hub_id())
    }

    pub fn active_peer(&self) -> Option<&str> {
        self.active_peer.as_deref()
    }

    pub fn is_locked(&self) -> bool {
        self.locked_to_screen
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    pub fn topology(&self) -> &GridTopology {
        &self.topology
    }

    pub fn online_peers(&self) -> &HashSet<String> {
        &self.online_peers
    }

    pub fn set_local_displays(&mut self, displays: Vec<DisplayRect>) {
        self.local_displays = displays;
    }

    pub fn on_peer_connected(&mut self, device_id: String, displays: Vec<DisplayRect>) {
        self.online_peers.insert(device_id.clone());
        self.peer_displays.insert(device_id, displays);
    }

    pub fn on_peer_displays_changed(&mut self, device_id: &str, displays: Vec<DisplayRect>) {
        self.peer_displays.insert(device_id.to_owned(), displays);
    }

    pub fn on_peer_disconnected(&mut self, device_id: &str) -> Vec<RouterAction> {
        self.online_peers.remove(device_id);
        self.peer_displays.remove(device_id);
        if self.active_peer.as_deref() == Some(device_id) {
            self.active_peer = None;
            self.clear_captured_state();
            let (x, y) = primary_display_center(&self.local_displays);
            return vec![RouterAction::ReleaseLocalCapture { x, y }];
        }
        Vec::new()
    }

    pub fn set_suspended(&mut self, suspended: bool) -> Vec<RouterAction> {
        if self.suspended == suspended {
            return Vec::new();
        }
        self.suspended = suspended;
        if suspended && self.active_peer.is_some() {
            return self.return_to_hub_center();
        }
        Vec::new()
    }

    /// Triggered when the Hub capture backend detects a barrier crossing on `edge`.
    pub fn on_local_edge_crossed(
        &mut self,
        edge: Edge,
        norm_pos_q16: u16,
        lock_state: u8,
    ) -> Vec<RouterAction> {
        if self.suspended || self.locked_to_screen || self.active_peer.is_some() {
            return Vec::new();
        }
        let Some(target) = self
            .topology
            .neighbor(self.topology.hub_id(), edge)
            .map(str::to_owned)
        else {
            return Vec::new();
        };
        if !self
            .topology
            .is_target_reachable(&target, &self.online_peers)
        {
            return Vec::new();
        }
        self.enter_peer(target, edge.opposite(), norm_pos_q16, lock_state)
    }

    /// Triggered when the active remote peer reaches one of its outer edges.
    pub fn on_peer_leave_request(
        &mut self,
        from_peer: &str,
        exit_edge: Edge,
        norm_pos_q16: u16,
        lock_state: u8,
    ) -> Vec<RouterAction> {
        if self.suspended || self.locked_to_screen {
            return Vec::new();
        }
        if self.active_peer.as_deref() != Some(from_peer) {
            return Vec::new();
        }
        let Some(target) = self
            .topology
            .neighbor(from_peer, exit_edge)
            .map(str::to_owned)
        else {
            return Vec::new();
        };
        if !self
            .topology
            .is_target_reachable(&target, &self.online_peers)
        {
            return Vec::new();
        }
        let mut actions = self.leave_current_peer();
        if target == self.topology.hub_id() {
            let filter = self
                .topology
                .peer_config(from_peer)
                .and_then(|c| c.edge_monitor.as_deref());
            let (x, y) = norm_q16_to_position(
                &self.local_displays,
                exit_edge.opposite(),
                filter,
                norm_pos_q16,
            );
            actions.push(RouterAction::ReleaseLocalCapture { x, y });
        } else {
            actions.extend(self.enter_peer(target, exit_edge.opposite(), norm_pos_q16, lock_state));
        }
        actions
    }

    /// Switch focus explicitly via CLI or hotkey (`"local"`, `"next"`, or `<device_id>`).
    pub fn switch_to(&mut self, target: &str) -> Result<Vec<RouterAction>, String> {
        if self.suspended {
            return Err("KVM is currently suspended".into());
        }
        let resolved = if target.eq_ignore_ascii_case("local") || target == self.topology.hub_id() {
            self.topology.hub_id().to_owned()
        } else if target.eq_ignore_ascii_case("next") {
            let order = self.topology.cycle_order(&self.online_peers);
            if order.len() <= 1 {
                return Ok(Vec::new());
            }
            let cur = self.active_device();
            let pos = order.iter().position(|id| id == cur).unwrap_or(0);
            order[(pos + 1) % order.len()].clone()
        } else if self
            .topology
            .is_target_reachable(target, &self.online_peers)
        {
            target.to_owned()
        } else {
            return Err(format!("peer '{target}' is not online or KVM is disabled"));
        };

        if resolved == self.active_device() {
            return Ok(Vec::new());
        }
        if resolved == self.topology.hub_id() {
            return Ok(self.return_to_hub_center());
        }
        let was_local = self.active_peer.is_none();
        let mut actions = self.leave_current_peer();
        if was_local {
            actions.push(RouterAction::BeginLocalCapture);
        }
        actions.extend(self.enter_peer(resolved, Edge::Top, 32768, 0));
        Ok(actions)
    }

    /// Process a captured relative pointer movement while controlling a remote peer.
    pub fn on_captured_motion(&self, dx_fp16: i32, dy_fp16: i32) -> Vec<RouterAction> {
        let Some(peer) = &self.active_peer else {
            return Vec::new();
        };
        if dx_fp16 == 0 && dy_fp16 == 0 {
            return Vec::new();
        }
        vec![RouterAction::SendToPeer {
            device_id: peer.clone(),
            message: KvmMessage::PointerMotionRel { dx_fp16, dy_fp16 },
        }]
    }

    /// Process a captured mouse button event while controlling a remote peer.
    pub fn on_captured_button(&mut self, button: MouseButton, pressed: bool) -> Vec<RouterAction> {
        let Some(peer) = &self.active_peer else {
            return Vec::new();
        };
        if pressed {
            self.remote_pressed_buttons |= button.bit();
        } else {
            self.remote_pressed_buttons &= !button.bit();
        }
        vec![RouterAction::SendToPeer {
            device_id: peer.clone(),
            message: KvmMessage::PointerButton { button, pressed },
        }]
    }

    /// Process a captured scroll event while controlling a remote peer.
    pub fn on_captured_scroll(&self, dx_v120: i32, dy_v120: i32) -> Vec<RouterAction> {
        let Some(peer) = &self.active_peer else {
            return Vec::new();
        };
        if dx_v120 == 0 && dy_v120 == 0 {
            return Vec::new();
        }
        vec![RouterAction::SendToPeer {
            device_id: peer.clone(),
            message: KvmMessage::PointerScroll { dx_v120, dy_v120 },
        }]
    }

    /// Process a captured physical key event. Intercepts emergency release,
    /// lock-to-screen, cycle-screen, and per-peer switch hotkeys locally before
    /// forwarding remapped key events to the active remote peer.
    pub fn on_captured_key(
        &mut self,
        usage_page: u8,
        usage: u16,
        pressed: bool,
    ) -> Vec<RouterAction> {
        let mod_bit = modifier_bit(usage_page, usage);
        if mod_bit != 0 {
            if pressed {
                self.captured_modifiers |= mod_bit;
            } else {
                self.captured_modifiers &= !mod_bit;
            }
        }

        if pressed && usage_page == crate::hid::USAGE_PAGE_KEYBOARD {
            let chord = (
                self.captured_modifiers & (MOD_CTRL | MOD_SHIFT | MOD_ALT | MOD_SUPER),
                usage,
            );
            if self.emergency_hotkey == Some(chord) {
                self.locked_to_screen = false;
                return self.return_to_hub_center();
            }
            if self.lock_hotkey == Some(chord) {
                self.locked_to_screen = !self.locked_to_screen;
                return Vec::new();
            }
            if self.cycle_hotkey == Some(chord)
                && let Ok(actions) = self.switch_to("next")
            {
                return actions;
            }
            if let Some(target_peer) = self.peer_hotkeys.get(&chord).cloned()
                && let Ok(actions) = self.switch_to(&target_peer)
            {
                return actions;
            }
        }

        let Some(peer) = self.active_peer.clone() else {
            return Vec::new();
        };
        let map = self
            .topology
            .peer_config(&peer)
            .map(|c| c.modifier_map)
            .unwrap_or_else(ModifierMap::identity);
        let Some((mapped_page, mapped_usage)) = remap_hid_key(usage_page, usage, map) else {
            return Vec::new();
        };
        if pressed {
            self.remote_pressed_keys.insert((mapped_page, mapped_usage));
        } else {
            self.remote_pressed_keys
                .remove(&(mapped_page, mapped_usage));
        }
        vec![RouterAction::SendToPeer {
            device_id: peer,
            message: KvmMessage::KeyEvent {
                usage_page: mapped_page,
                usage: mapped_usage,
                pressed,
            },
        }]
    }

    /// Force emergency return to the local Hub from any state.
    pub fn force_return_local(&mut self) -> Vec<RouterAction> {
        self.locked_to_screen = false;
        self.return_to_hub_center()
    }

    /// Release local capture near the edge without jumping to center or clearing
    /// `locked_to_screen` (used when an edge hit is rejected by SwitchGuard,
    /// screen lock, or an offline neighbor).
    pub fn reject_local_edge_crossing(&self, edge: Edge, norm_pos_q16: u16) -> Vec<RouterAction> {
        let (x, y) = norm_q16_to_position(&self.local_displays, edge, None, norm_pos_q16);
        vec![RouterAction::ReleaseLocalCapture { x, y }]
    }

    fn return_to_hub_center(&mut self) -> Vec<RouterAction> {
        let mut actions = self.leave_current_peer();
        let (x, y) = primary_display_center(&self.local_displays);
        actions.push(RouterAction::ReleaseLocalCapture { x, y });
        actions
    }

    fn enter_peer(
        &mut self,
        device_id: String,
        entry_edge: Edge,
        norm_pos_q16: u16,
        lock_state: u8,
    ) -> Vec<RouterAction> {
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.active_peer = Some(device_id.clone());
        self.clear_captured_state();
        let mut actions = Vec::with_capacity(2);
        if self.wake_on_enter {
            actions.push(RouterAction::SendToPeer {
                device_id: device_id.clone(),
                message: KvmMessage::WakeDisplay,
            });
        }
        actions.push(RouterAction::SendToPeer {
            device_id,
            message: KvmMessage::Enter {
                entry_edge,
                norm_pos_q16,
                lock_state,
                seq,
            },
        });
        actions
    }

    fn leave_current_peer(&mut self) -> Vec<RouterAction> {
        let Some(peer) = self.active_peer.take() else {
            return Vec::new();
        };
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        let had_pressed = !self.remote_pressed_keys.is_empty() || self.remote_pressed_buttons != 0;
        self.clear_captured_state();
        let mut actions = Vec::with_capacity(2);
        if had_pressed {
            actions.push(RouterAction::SendToPeer {
                device_id: peer.clone(),
                message: KvmMessage::ReleaseAll,
            });
        }
        actions.push(RouterAction::SendToPeer {
            device_id: peer,
            message: KvmMessage::Leave { seq },
        });
        actions
    }

    fn clear_captured_state(&mut self) {
        self.remote_pressed_keys.clear();
        self.remote_pressed_buttons = 0;
        self.captured_modifiers = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::{
        HID_KEY_ESCAPE, HID_KEY_LEFT_ALT, HID_KEY_LEFT_CTRL, HID_KEY_LEFT_SHIFT,
        HID_KEY_LEFT_SUPER, HID_KEY_SCROLL_LOCK, USAGE_PAGE_KEYBOARD,
    };
    use toolbox_core::{GridCell, LinkPeerConfig};

    fn sample_router() -> HubRouter {
        let topo = LinkTopologyConfig {
            hub_cell: GridCell::new(2, 2),
            peers: vec![
                LinkPeerConfig {
                    device_id: "w11".into(),
                    cell: GridCell::new(2, 3),
                    ..Default::default()
                },
                LinkPeerConfig {
                    device_id: "mbp".into(),
                    cell: GridCell::new(3, 3),
                    modifier_map: ModifierMap::swap_ctrl_super(),
                    ..Default::default()
                },
            ],
        };
        let mut router = HubRouter::new(
            "u26",
            &topo,
            &LinkKvmConfig::default(),
            vec![DisplayRect {
                name: "HDMI-A-1".into(),
                x: 0,
                y: 0,
                width: 2048,
                height: 1152,
                scale_pct: 100,
                primary: true,
            }],
        );
        router.on_peer_connected("w11".into(), vec![]);
        router.on_peer_connected("mbp".into(), vec![]);
        router
    }

    #[test]
    fn multi_hop_hub_to_w11_to_mbp_and_modifier_remap_work() {
        let mut router = sample_router();
        // Cross bottom edge of u26 -> enter w11 from Top.
        let actions = router.on_local_edge_crossed(Edge::Bottom, 32768, 0);
        assert_eq!(router.active_device(), "w11");
        assert!(actions.iter().any(|a| matches!(
            a,
            RouterAction::SendToPeer {
                device_id,
                message: KvmMessage::Enter { entry_edge: Edge::Top, .. }
            } if device_id == "w11"
        )));

        // Hold a key on w11, then cross w11's right edge -> directly enter mbp from Left,
        // releasing held keys on w11 first.
        let _ = router.on_captured_key(USAGE_PAGE_KEYBOARD, 0x04, true);
        let actions = router.on_peer_leave_request("w11", Edge::Right, 16384, 0);
        assert_eq!(router.active_device(), "mbp");
        assert!(actions.iter().any(|a| matches!(
            a,
            RouterAction::SendToPeer {
                device_id,
                message: KvmMessage::ReleaseAll
            } if device_id == "w11"
        )));
        assert!(actions.iter().any(|a| matches!(
            a,
            RouterAction::SendToPeer {
                device_id,
                message: KvmMessage::Enter { entry_edge: Edge::Left, .. }
            } if device_id == "mbp"
        )));

        // On mbp, Left Ctrl remaps to Left Super (Cmd).
        let key_actions = router.on_captured_key(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_CTRL, true);
        assert_eq!(
            key_actions,
            vec![RouterAction::SendToPeer {
                device_id: "mbp".into(),
                message: KvmMessage::KeyEvent {
                    usage_page: USAGE_PAGE_KEYBOARD,
                    usage: HID_KEY_LEFT_SUPER,
                    pressed: true,
                }
            }]
        );
    }

    #[test]
    fn emergency_release_chord_forces_return_to_hub_and_clears_stuck_keys() {
        let mut router = sample_router();
        let _ = router.on_local_edge_crossed(Edge::Bottom, 32768, 0);
        assert_eq!(router.active_device(), "w11");

        // Lock to screen with ScrollLock -> edge leave ignored.
        let _ = router.on_captured_key(USAGE_PAGE_KEYBOARD, HID_KEY_SCROLL_LOCK, true);
        assert!(router.is_locked());
        assert!(
            router
                .on_peer_leave_request("w11", Edge::Top, 32768, 0)
                .is_empty()
        );

        // Press Ctrl + Alt + Shift + Escape -> emergency release unlocks and returns!
        let _ = router.on_captured_key(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_CTRL, true);
        let _ = router.on_captured_key(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_ALT, true);
        let _ = router.on_captured_key(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_SHIFT, true);
        let actions = router.on_captured_key(USAGE_PAGE_KEYBOARD, HID_KEY_ESCAPE, true);
        assert_eq!(router.active_device(), "u26");
        assert!(!router.is_locked());
        assert!(actions.iter().any(|a| matches!(
            a,
            RouterAction::SendToPeer {
                message: KvmMessage::ReleaseAll,
                ..
            }
        )));
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, RouterAction::ReleaseLocalCapture { .. }))
        );
    }

    #[test]
    fn disconnect_while_active_releases_local_capture_immediately() {
        let mut router = sample_router();
        let _ = router.on_local_edge_crossed(Edge::Bottom, 32768, 0);
        let actions = router.on_peer_disconnected("w11");
        assert_eq!(router.active_device(), "u26");
        assert!(matches!(
            actions.as_slice(),
            [RouterAction::ReleaseLocalCapture { .. }]
        ));
    }

    #[test]
    fn reject_local_edge_crossing_preserves_lock_and_stays_near_edge() {
        let mut router = sample_router();
        router.locked_to_screen = true;
        assert!(
            router
                .on_local_edge_crossed(Edge::Bottom, 32768, 0)
                .is_empty()
        );
        let actions = router.reject_local_edge_crossing(Edge::Bottom, 32768);
        assert!(router.is_locked());
        assert_eq!(router.active_device(), "u26");
        match actions.as_slice() {
            [RouterAction::ReleaseLocalCapture { x, y }] => {
                assert!(*y > 1000, "expected warp near bottom edge, got y={y}");
                assert!(
                    (*x - 1024).abs() <= 4,
                    "expected x near midpoint, got x={x}"
                );
            }
            other => panic!("unexpected actions: {other:?}"),
        }
    }
}
