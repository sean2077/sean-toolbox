//! Narrow IPC protocol between user-mode `sean-toolbox` and the optional
//! Windows elevated service (`sean-toolbox-kvm-service.exe`).
//!
//! Security boundary: the service exposes ONLY input injection & display query
//! primitives—never process execution, file access, or registry operations.

use crate::protocol::{DisplayRect, Edge};
use serde::{Deserialize, Serialize};

pub const WINDOWS_KVM_PIPE_NAME: &str = r"\\.\pipe\sean-toolbox-kvm-v1";
pub const MAX_IPC_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ElevatedRequest {
    Ping,
    GetDisplays,
    Enter {
        entry_edge: Edge,
        norm_pos_q16: u16,
        lock_state: u8,
    },
    Leave,
    MotionRel {
        dx_fp16: i32,
        dy_fp16: i32,
    },
    Button {
        button: u8,
        pressed: bool,
    },
    Scroll {
        dx_v120: i32,
        dy_v120: i32,
    },
    Key {
        usage_page: u8,
        usage: u16,
        pressed: bool,
    },
    ReleaseAll,
    WakeDisplay,
    SetPreventSleep {
        active: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ElevatedResponse {
    Ok {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leave_edge: Option<Edge>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        norm_pos_q16: Option<u16>,
    },
    Pong {
        elevated: bool,
        session_id: u32,
    },
    Displays {
        displays: Vec<DisplayRect>,
    },
    Err {
        message: String,
    },
}

pub fn encode_line<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() + 1 > MAX_IPC_LINE_BYTES {
        return Err("elevated IPC line exceeds limit".into());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn decode_line<T: for<'de> Deserialize<'de>>(line: &[u8]) -> Result<T, String> {
    if line.len() > MAX_IPC_LINE_BYTES {
        return Err("elevated IPC line too large".into());
    }
    serde_json::from_slice(line).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elevated_ipc_messages_round_trip() {
        let reqs = [
            ElevatedRequest::Ping,
            ElevatedRequest::GetDisplays,
            ElevatedRequest::Enter {
                entry_edge: Edge::Top,
                norm_pos_q16: 32768,
                lock_state: 0,
            },
            ElevatedRequest::MotionRel {
                dx_fp16: 65536,
                dy_fp16: -32768,
            },
            ElevatedRequest::Button {
                button: 4,
                pressed: true,
            },
            ElevatedRequest::Scroll {
                dx_v120: 0,
                dy_v120: 120,
            },
            ElevatedRequest::Key {
                usage_page: 0x07,
                usage: 0x04,
                pressed: true,
            },
            ElevatedRequest::ReleaseAll,
            ElevatedRequest::Leave,
        ];
        for r in &reqs {
            let line = encode_line(r).unwrap();
            assert!(line.ends_with(b"\n"));
            let decoded: ElevatedRequest = decode_line(&line).unwrap();
            assert_eq!(&decoded, r);
        }
        let resp = ElevatedResponse::Ok {
            leave_edge: Some(Edge::Top),
            norm_pos_q16: Some(1024),
        };
        let line = encode_line(&resp).unwrap();
        let decoded: ElevatedResponse = decode_line(&line).unwrap();
        assert_eq!(decoded, resp);
    }
}
