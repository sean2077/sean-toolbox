//! Compact binary wire protocol for KVM input sharing carried inside Noise NNpsk0.
//!
//! Control/handshake messages (`0x01..=0x03`) use JSON payloads for clarity,
//! while high-frequency input and focus messages (`0x10..=0x32`) use fixed-size
//! little-endian binary payloads (< 16 bytes) for minimal latency and zero
//! JSON allocation on the hot path.

use serde::{Deserialize, Serialize};
use toolbox_link_net::validate_device_id;

pub const KVM_PROTO_VERSION: u16 = 1;
pub const MAX_KVM_PACKET_BYTES: usize = 32 * 1024;
pub const MAX_DISPLAYS: usize = 16;

/// Screen boundary edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Edge {
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
}

impl Edge {
    pub const ALL: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom];

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Left),
            1 => Some(Self::Right),
            2 => Some(Self::Top),
            3 => Some(Self::Bottom),
            _ => None,
        }
    }

    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }

    pub const fn grid_delta(self) -> (i32, i32) {
        match self {
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
            Self::Top => (0, -1),
            Self::Bottom => (0, 1),
        }
    }

    pub const fn is_vertical_edge(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// 5-button mouse numbering shared across all backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MouseButton {
    Left = 1,
    Right = 2,
    Middle = 3,
    Back = 4,
    Forward = 5,
}

impl MouseButton {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Left),
            2 => Some(Self::Right),
            3 => Some(Self::Middle),
            4 => Some(Self::Back),
            5 => Some(Self::Forward),
            _ => None,
        }
    }

    pub const fn bit(self) -> u8 {
        1u8 << ((self as u8) - 1)
    }
}

/// Logical display geometry reported by a host or client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayRect {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_pct: u16,
    pub primary: bool,
}

impl DisplayRect {
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.len() > 128 || self.name.bytes().any(|b| b == 0 || b.is_ascii_control()) {
            return Err("invalid display name".into());
        }
        if self.width == 0 || self.height == 0 || self.width > 32768 || self.height > 32768 {
            return Err("invalid display dimensions".into());
        }
        Ok(())
    }
}

/// Lock-key state bitmask carried in `Enter`.
pub const LOCK_CAPS: u8 = 0x01;
pub const LOCK_NUM: u8 = 0x02;
pub const LOCK_SCROLL: u8 = 0x04;

/// 16.16 fixed-point conversion helpers for sub-pixel mouse motion.
pub fn f64_to_fp16(v: f64) -> i32 {
    let scaled = (v * 65536.0).round();
    scaled.clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

pub fn fp16_to_f64(v: i32) -> f64 {
    (v as f64) / 65536.0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KvmMessage {
    Hello {
        proto_ver: u16,
        device_id: String,
        device_name: String,
        os: String,
        displays: Vec<DisplayRect>,
        elevated: bool,
    },
    Welcome {
        accepted: bool,
        reason: Option<String>,
        heartbeat_ms: u32,
        hub_device_id: String,
        hub_device_name: String,
    },
    DisplaysChanged {
        displays: Vec<DisplayRect>,
    },
    Enter {
        entry_edge: Edge,
        norm_pos_q16: u16,
        lock_state: u8,
        seq: u32,
    },
    Leave {
        seq: u32,
    },
    LeaveRequest {
        exit_edge: Edge,
        norm_pos_q16: u16,
        seq: u32,
    },
    PointerMotionRel {
        dx_fp16: i32,
        dy_fp16: i32,
    },
    PointerButton {
        button: MouseButton,
        pressed: bool,
    },
    PointerScroll {
        dx_v120: i32,
        dy_v120: i32,
    },
    KeyEvent {
        usage_page: u8,
        usage: u16,
        pressed: bool,
    },
    ReleaseAll,
    Ping {
        ts_ms: u64,
    },
    Pong {
        ts_ms: u64,
    },
    WakeDisplay,
}

const TAG_HELLO: u8 = 0x01;
const TAG_WELCOME: u8 = 0x02;
const TAG_DISPLAYS_CHANGED: u8 = 0x03;
const TAG_ENTER: u8 = 0x10;
const TAG_LEAVE: u8 = 0x11;
const TAG_LEAVE_REQUEST: u8 = 0x12;
const TAG_POINTER_REL: u8 = 0x20;
const TAG_POINTER_BUTTON: u8 = 0x21;
const TAG_POINTER_SCROLL: u8 = 0x22;
const TAG_KEY_EVENT: u8 = 0x23;
const TAG_RELEASE_ALL: u8 = 0x24;
const TAG_PING: u8 = 0x30;
const TAG_PONG: u8 = 0x31;
const TAG_WAKE_DISPLAY: u8 = 0x32;

#[derive(Serialize, Deserialize)]
struct HelloPayload {
    proto_ver: u16,
    device_id: String,
    device_name: String,
    os: String,
    displays: Vec<DisplayRect>,
    elevated: bool,
}

#[derive(Serialize, Deserialize)]
struct WelcomePayload {
    accepted: bool,
    reason: Option<String>,
    heartbeat_ms: u32,
    #[serde(default)]
    hub_device_id: String,
    #[serde(default)]
    hub_device_name: String,
}

#[derive(Serialize, Deserialize)]
struct DisplaysPayload {
    displays: Vec<DisplayRect>,
}

impl KvmMessage {
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(16);
        match self {
            Self::Hello {
                proto_ver,
                device_id,
                device_name,
                os,
                displays,
                elevated,
            } => {
                out.push(TAG_HELLO);
                let json = serde_json::to_vec(&HelloPayload {
                    proto_ver: *proto_ver,
                    device_id: device_id.clone(),
                    device_name: device_name.clone(),
                    os: os.clone(),
                    displays: displays.clone(),
                    elevated: *elevated,
                })
                .map_err(|e| e.to_string())?;
                out.extend_from_slice(&json);
            }
            Self::Welcome {
                accepted,
                reason,
                heartbeat_ms,
                hub_device_id,
                hub_device_name,
            } => {
                out.push(TAG_WELCOME);
                let json = serde_json::to_vec(&WelcomePayload {
                    accepted: *accepted,
                    reason: reason.clone(),
                    heartbeat_ms: *heartbeat_ms,
                    hub_device_id: hub_device_id.clone(),
                    hub_device_name: hub_device_name.clone(),
                })
                .map_err(|e| e.to_string())?;
                out.extend_from_slice(&json);
            }
            Self::DisplaysChanged { displays } => {
                out.push(TAG_DISPLAYS_CHANGED);
                let json = serde_json::to_vec(&DisplaysPayload {
                    displays: displays.clone(),
                })
                .map_err(|e| e.to_string())?;
                out.extend_from_slice(&json);
            }
            Self::Enter {
                entry_edge,
                norm_pos_q16,
                lock_state,
                seq,
            } => {
                out.push(TAG_ENTER);
                out.push(*entry_edge as u8);
                out.extend_from_slice(&norm_pos_q16.to_le_bytes());
                out.push(*lock_state);
                out.extend_from_slice(&seq.to_le_bytes());
            }
            Self::Leave { seq } => {
                out.push(TAG_LEAVE);
                out.extend_from_slice(&seq.to_le_bytes());
            }
            Self::LeaveRequest {
                exit_edge,
                norm_pos_q16,
                seq,
            } => {
                out.push(TAG_LEAVE_REQUEST);
                out.push(*exit_edge as u8);
                out.extend_from_slice(&norm_pos_q16.to_le_bytes());
                out.extend_from_slice(&seq.to_le_bytes());
            }
            Self::PointerMotionRel { dx_fp16, dy_fp16 } => {
                out.push(TAG_POINTER_REL);
                out.extend_from_slice(&dx_fp16.to_le_bytes());
                out.extend_from_slice(&dy_fp16.to_le_bytes());
            }
            Self::PointerButton { button, pressed } => {
                out.push(TAG_POINTER_BUTTON);
                out.push(*button as u8);
                out.push(u8::from(*pressed));
            }
            Self::PointerScroll { dx_v120, dy_v120 } => {
                out.push(TAG_POINTER_SCROLL);
                out.extend_from_slice(&dx_v120.to_le_bytes());
                out.extend_from_slice(&dy_v120.to_le_bytes());
            }
            Self::KeyEvent {
                usage_page,
                usage,
                pressed,
            } => {
                out.push(TAG_KEY_EVENT);
                out.push(*usage_page);
                out.extend_from_slice(&usage.to_le_bytes());
                out.push(u8::from(*pressed));
            }
            Self::ReleaseAll => out.push(TAG_RELEASE_ALL),
            Self::Ping { ts_ms } => {
                out.push(TAG_PING);
                out.extend_from_slice(&ts_ms.to_le_bytes());
            }
            Self::Pong { ts_ms } => {
                out.push(TAG_PONG);
                out.extend_from_slice(&ts_ms.to_le_bytes());
            }
            Self::WakeDisplay => out.push(TAG_WAKE_DISPLAY),
        }
        if out.len() > MAX_KVM_PACKET_BYTES {
            return Err("KVM packet too large".into());
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > MAX_KVM_PACKET_BYTES {
            return Err("invalid KVM packet size".into());
        }
        let (&tag, rest) = bytes.split_first().unwrap();
        match tag {
            TAG_HELLO => {
                let p: HelloPayload = serde_json::from_slice(rest).map_err(|e| e.to_string())?;
                validate_device_id(&p.device_id)?;
                if p.displays.len() > MAX_DISPLAYS {
                    return Err("too many displays".into());
                }
                for d in &p.displays {
                    d.validate()?;
                }
                Ok(Self::Hello {
                    proto_ver: p.proto_ver,
                    device_id: p.device_id,
                    device_name: p.device_name,
                    os: p.os,
                    displays: p.displays,
                    elevated: p.elevated,
                })
            }
            TAG_WELCOME => {
                let p: WelcomePayload = serde_json::from_slice(rest).map_err(|e| e.to_string())?;
                Ok(Self::Welcome {
                    accepted: p.accepted,
                    reason: p.reason,
                    heartbeat_ms: p.heartbeat_ms,
                    hub_device_id: p.hub_device_id,
                    hub_device_name: p.hub_device_name,
                })
            }
            TAG_DISPLAYS_CHANGED => {
                let p: DisplaysPayload = serde_json::from_slice(rest).map_err(|e| e.to_string())?;
                if p.displays.len() > MAX_DISPLAYS {
                    return Err("too many displays".into());
                }
                for d in &p.displays {
                    d.validate()?;
                }
                Ok(Self::DisplaysChanged {
                    displays: p.displays,
                })
            }
            TAG_ENTER => {
                if rest.len() != 8 {
                    return Err("invalid Enter length".into());
                }
                let entry_edge = Edge::from_u8(rest[0]).ok_or("invalid edge")?;
                let norm_pos_q16 = u16::from_le_bytes([rest[1], rest[2]]);
                let lock_state = rest[3];
                let seq = u32::from_le_bytes(rest[4..8].try_into().unwrap());
                Ok(Self::Enter {
                    entry_edge,
                    norm_pos_q16,
                    lock_state,
                    seq,
                })
            }
            TAG_LEAVE => {
                if rest.len() != 4 {
                    return Err("invalid Leave length".into());
                }
                let seq = u32::from_le_bytes(rest[0..4].try_into().unwrap());
                Ok(Self::Leave { seq })
            }
            TAG_LEAVE_REQUEST => {
                if rest.len() != 7 {
                    return Err("invalid LeaveRequest length".into());
                }
                let exit_edge = Edge::from_u8(rest[0]).ok_or("invalid edge")?;
                let norm_pos_q16 = u16::from_le_bytes([rest[1], rest[2]]);
                let seq = u32::from_le_bytes(rest[3..7].try_into().unwrap());
                Ok(Self::LeaveRequest {
                    exit_edge,
                    norm_pos_q16,
                    seq,
                })
            }
            TAG_POINTER_REL => {
                if rest.len() != 8 {
                    return Err("invalid PointerMotionRel length".into());
                }
                let dx_fp16 = i32::from_le_bytes(rest[0..4].try_into().unwrap());
                let dy_fp16 = i32::from_le_bytes(rest[4..8].try_into().unwrap());
                Ok(Self::PointerMotionRel { dx_fp16, dy_fp16 })
            }
            TAG_POINTER_BUTTON => {
                if rest.len() != 2 {
                    return Err("invalid PointerButton length".into());
                }
                let button = MouseButton::from_u8(rest[0]).ok_or("invalid mouse button")?;
                let pressed = rest[1] != 0;
                Ok(Self::PointerButton { button, pressed })
            }
            TAG_POINTER_SCROLL => {
                if rest.len() != 8 {
                    return Err("invalid PointerScroll length".into());
                }
                let dx_v120 = i32::from_le_bytes(rest[0..4].try_into().unwrap());
                let dy_v120 = i32::from_le_bytes(rest[4..8].try_into().unwrap());
                Ok(Self::PointerScroll { dx_v120, dy_v120 })
            }
            TAG_KEY_EVENT => {
                if rest.len() != 4 {
                    return Err("invalid KeyEvent length".into());
                }
                let usage_page = rest[0];
                let usage = u16::from_le_bytes([rest[1], rest[2]]);
                let pressed = rest[3] != 0;
                Ok(Self::KeyEvent {
                    usage_page,
                    usage,
                    pressed,
                })
            }
            TAG_RELEASE_ALL => {
                if !rest.is_empty() {
                    return Err("invalid ReleaseAll length".into());
                }
                Ok(Self::ReleaseAll)
            }
            TAG_PING => {
                if rest.len() != 8 {
                    return Err("invalid Ping length".into());
                }
                Ok(Self::Ping {
                    ts_ms: u64::from_le_bytes(rest[0..8].try_into().unwrap()),
                })
            }
            TAG_PONG => {
                if rest.len() != 8 {
                    return Err("invalid Pong length".into());
                }
                Ok(Self::Pong {
                    ts_ms: u64::from_le_bytes(rest[0..8].try_into().unwrap()),
                })
            }
            TAG_WAKE_DISPLAY => {
                if !rest.is_empty() {
                    return Err("invalid WakeDisplay length".into());
                }
                Ok(Self::WakeDisplay)
            }
            _ => Err(format!("unknown KVM message tag 0x{tag:02x}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_kvm_messages_round_trip_compactly() {
        let messages = [
            KvmMessage::Hello {
                proto_ver: KVM_PROTO_VERSION,
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                os: "windows".into(),
                displays: vec![DisplayRect {
                    name: "DISPLAY1".into(),
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                    scale_pct: 150,
                    primary: true,
                }],
                elevated: true,
            },
            KvmMessage::Welcome {
                accepted: true,
                reason: None,
                heartbeat_ms: 5000,
                hub_device_id: "u26".into(),
                hub_device_name: "sean-ubuntu".into(),
            },
            KvmMessage::DisplaysChanged { displays: vec![] },
            KvmMessage::Enter {
                entry_edge: Edge::Top,
                norm_pos_q16: 32768,
                lock_state: LOCK_NUM,
                seq: 9,
            },
            KvmMessage::Leave { seq: 10 },
            KvmMessage::LeaveRequest {
                exit_edge: Edge::Top,
                norm_pos_q16: 12345,
                seq: 11,
            },
            KvmMessage::PointerMotionRel {
                dx_fp16: f64_to_fp16(-12.5),
                dy_fp16: f64_to_fp16(3.25),
            },
            KvmMessage::PointerButton {
                button: MouseButton::Back,
                pressed: true,
            },
            KvmMessage::PointerScroll {
                dx_v120: 0,
                dy_v120: -120,
            },
            KvmMessage::KeyEvent {
                usage_page: 0x07,
                usage: 0x04,
                pressed: true,
            },
            KvmMessage::ReleaseAll,
            KvmMessage::Ping { ts_ms: 123456789 },
            KvmMessage::Pong { ts_ms: 123456789 },
            KvmMessage::WakeDisplay,
        ];
        for msg in &messages {
            let encoded = msg.encode().unwrap();
            let decoded = KvmMessage::decode(&encoded).unwrap();
            assert_eq!(&decoded, msg);
        }
        // Verify hot-path sizes.
        assert_eq!(
            KvmMessage::PointerMotionRel {
                dx_fp16: 1,
                dy_fp16: 2
            }
            .encode()
            .unwrap()
            .len(),
            9
        );
        assert_eq!(
            KvmMessage::KeyEvent {
                usage_page: 0x07,
                usage: 0x04,
                pressed: true
            }
            .encode()
            .unwrap()
            .len(),
            5
        );
    }
}
