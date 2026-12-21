//! Narrow binary streaming IPC protocol between user-mode `sean-toolbox` and
//! the optional Windows elevated service (`sean-toolbox-kvm-service.exe`).
//!
//! Uses two unidirectional SDDL-protected named pipes for full-duplex,
//! zero-round-trip, zero-allocation input streaming:
//! - `WINDOWS_KVM_CMD_PIPE`: Host -> Broker fire-and-forget binary commands
//! - `WINDOWS_KVM_EVT_PIPE`: Broker -> Host async events (`Pong`, `LeaveRequested`)
//!
//! Security boundary: the service exposes ONLY input injection & display query
//! primitives—never process execution, file access, or registry operations.

use crate::protocol::Edge;
use std::io::{self, Read};

pub const WINDOWS_KVM_CMD_PIPE: &str = r"\\.\pipe\sean-toolbox-kvm-v1";
pub const WINDOWS_KVM_EVT_PIPE: &str = r"\\.\pipe\sean-toolbox-kvm-ev-v1";

pub const CMD_MOTION_REL: u8 = 0x01;
pub const CMD_BUTTON: u8 = 0x02;
pub const CMD_SCROLL: u8 = 0x03;
pub const CMD_KEY: u8 = 0x04;
pub const CMD_ENTER: u8 = 0x05;
pub const CMD_LEAVE: u8 = 0x06;
pub const CMD_RELEASE_ALL: u8 = 0x07;
pub const CMD_WAKE_DISPLAY: u8 = 0x08;
pub const CMD_SET_PREVENT_SLEEP: u8 = 0x09;
pub const CMD_PING: u8 = 0x0A;

pub const EVT_PONG: u8 = 0x81;
pub const EVT_LEAVE_REQUESTED: u8 = 0x82;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevatedCmd {
    Ping,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevatedEvt {
    Pong { elevated: bool, session_id: u32 },
    LeaveRequested { exit_edge: Edge, norm_pos_q16: u16 },
}

/// Encode a command into a stack buffer with zero heap allocations.
pub fn encode_cmd_into(cmd: &ElevatedCmd, buf: &mut [u8; 16]) -> usize {
    match *cmd {
        ElevatedCmd::MotionRel { dx_fp16, dy_fp16 } => {
            buf[0] = CMD_MOTION_REL;
            buf[1..5].copy_from_slice(&dx_fp16.to_le_bytes());
            buf[5..9].copy_from_slice(&dy_fp16.to_le_bytes());
            9
        }
        ElevatedCmd::Button { button, pressed } => {
            buf[0] = CMD_BUTTON;
            buf[1] = button;
            buf[2] = u8::from(pressed);
            3
        }
        ElevatedCmd::Scroll { dx_v120, dy_v120 } => {
            buf[0] = CMD_SCROLL;
            buf[1..5].copy_from_slice(&dx_v120.to_le_bytes());
            buf[5..9].copy_from_slice(&dy_v120.to_le_bytes());
            9
        }
        ElevatedCmd::Key {
            usage_page,
            usage,
            pressed,
        } => {
            buf[0] = CMD_KEY;
            buf[1] = usage_page;
            buf[2..4].copy_from_slice(&usage.to_le_bytes());
            buf[4] = u8::from(pressed);
            5
        }
        ElevatedCmd::Enter {
            entry_edge,
            norm_pos_q16,
            lock_state,
        } => {
            buf[0] = CMD_ENTER;
            buf[1] = entry_edge as u8;
            buf[2..4].copy_from_slice(&norm_pos_q16.to_le_bytes());
            buf[4] = lock_state;
            5
        }
        ElevatedCmd::Leave => {
            buf[0] = CMD_LEAVE;
            1
        }
        ElevatedCmd::ReleaseAll => {
            buf[0] = CMD_RELEASE_ALL;
            1
        }
        ElevatedCmd::WakeDisplay => {
            buf[0] = CMD_WAKE_DISPLAY;
            1
        }
        ElevatedCmd::SetPreventSleep { active } => {
            buf[0] = CMD_SET_PREVENT_SLEEP;
            buf[1] = u8::from(active);
            2
        }
        ElevatedCmd::Ping => {
            buf[0] = CMD_PING;
            1
        }
    }
}

pub fn read_cmd<R: Read>(reader: &mut R) -> io::Result<ElevatedCmd> {
    let mut tag = [0u8; 1];
    reader.read_exact(&mut tag)?;
    match tag[0] {
        CMD_MOTION_REL => {
            let mut body = [0u8; 8];
            reader.read_exact(&mut body)?;
            Ok(ElevatedCmd::MotionRel {
                dx_fp16: i32::from_le_bytes(body[0..4].try_into().unwrap()),
                dy_fp16: i32::from_le_bytes(body[4..8].try_into().unwrap()),
            })
        }
        CMD_BUTTON => {
            let mut body = [0u8; 2];
            reader.read_exact(&mut body)?;
            Ok(ElevatedCmd::Button {
                button: body[0],
                pressed: body[1] != 0,
            })
        }
        CMD_SCROLL => {
            let mut body = [0u8; 8];
            reader.read_exact(&mut body)?;
            Ok(ElevatedCmd::Scroll {
                dx_v120: i32::from_le_bytes(body[0..4].try_into().unwrap()),
                dy_v120: i32::from_le_bytes(body[4..8].try_into().unwrap()),
            })
        }
        CMD_KEY => {
            let mut body = [0u8; 4];
            reader.read_exact(&mut body)?;
            Ok(ElevatedCmd::Key {
                usage_page: body[0],
                usage: u16::from_le_bytes(body[1..3].try_into().unwrap()),
                pressed: body[3] != 0,
            })
        }
        CMD_ENTER => {
            let mut body = [0u8; 4];
            reader.read_exact(&mut body)?;
            let entry_edge = Edge::from_u8(body[0])
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid edge"))?;
            Ok(ElevatedCmd::Enter {
                entry_edge,
                norm_pos_q16: u16::from_le_bytes(body[1..3].try_into().unwrap()),
                lock_state: body[3],
            })
        }
        CMD_LEAVE => Ok(ElevatedCmd::Leave),
        CMD_RELEASE_ALL => Ok(ElevatedCmd::ReleaseAll),
        CMD_WAKE_DISPLAY => Ok(ElevatedCmd::WakeDisplay),
        CMD_SET_PREVENT_SLEEP => {
            let mut body = [0u8; 1];
            reader.read_exact(&mut body)?;
            Ok(ElevatedCmd::SetPreventSleep {
                active: body[0] != 0,
            })
        }
        CMD_PING => Ok(ElevatedCmd::Ping),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown elevated cmd tag 0x{other:02x}"),
        )),
    }
}

pub fn encode_evt_into(evt: &ElevatedEvt, buf: &mut [u8; 8]) -> usize {
    match *evt {
        ElevatedEvt::Pong {
            elevated,
            session_id,
        } => {
            buf[0] = EVT_PONG;
            buf[1] = u8::from(elevated);
            buf[2..6].copy_from_slice(&session_id.to_le_bytes());
            6
        }
        ElevatedEvt::LeaveRequested {
            exit_edge,
            norm_pos_q16,
        } => {
            buf[0] = EVT_LEAVE_REQUESTED;
            buf[1] = exit_edge as u8;
            buf[2..4].copy_from_slice(&norm_pos_q16.to_le_bytes());
            4
        }
    }
}

pub fn read_evt<R: Read>(reader: &mut R) -> io::Result<ElevatedEvt> {
    let mut tag = [0u8; 1];
    reader.read_exact(&mut tag)?;
    match tag[0] {
        EVT_PONG => {
            let mut body = [0u8; 5];
            reader.read_exact(&mut body)?;
            Ok(ElevatedEvt::Pong {
                elevated: body[0] != 0,
                session_id: u32::from_le_bytes(body[1..5].try_into().unwrap()),
            })
        }
        EVT_LEAVE_REQUESTED => {
            let mut body = [0u8; 3];
            reader.read_exact(&mut body)?;
            let exit_edge = Edge::from_u8(body[0])
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid edge"))?;
            Ok(ElevatedEvt::LeaveRequested {
                exit_edge,
                norm_pos_q16: u16::from_le_bytes(body[1..3].try_into().unwrap()),
            })
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown elevated evt tag 0x{other:02x}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn elevated_binary_ipc_messages_round_trip() {
        let cmds = [
            ElevatedCmd::Ping,
            ElevatedCmd::Enter {
                entry_edge: Edge::Top,
                norm_pos_q16: 32768,
                lock_state: 1,
            },
            ElevatedCmd::MotionRel {
                dx_fp16: 65536,
                dy_fp16: -32768,
            },
            ElevatedCmd::Button {
                button: 4,
                pressed: true,
            },
            ElevatedCmd::Scroll {
                dx_v120: 0,
                dy_v120: 120,
            },
            ElevatedCmd::Key {
                usage_page: 0x07,
                usage: 0x04,
                pressed: true,
            },
            ElevatedCmd::ReleaseAll,
            ElevatedCmd::WakeDisplay,
            ElevatedCmd::SetPreventSleep { active: true },
            ElevatedCmd::Leave,
        ];
        let mut wire = Vec::new();
        let mut scratch = [0u8; 16];
        for c in &cmds {
            let n = encode_cmd_into(c, &mut scratch);
            wire.extend_from_slice(&scratch[..n]);
        }
        let mut cur = Cursor::new(wire);
        for expected in &cmds {
            assert_eq!(read_cmd(&mut cur).unwrap(), *expected);
        }

        let evts = [
            ElevatedEvt::Pong {
                elevated: true,
                session_id: 1,
            },
            ElevatedEvt::LeaveRequested {
                exit_edge: Edge::Top,
                norm_pos_q16: 1024,
            },
        ];
        let mut ewire = Vec::new();
        let mut escratch = [0u8; 8];
        for e in &evts {
            let n = encode_evt_into(e, &mut escratch);
            ewire.extend_from_slice(&escratch[..n]);
        }
        let mut ecur = Cursor::new(ewire);
        for expected in &evts {
            assert_eq!(read_evt(&mut ecur).unwrap(), *expected);
        }
    }
}
