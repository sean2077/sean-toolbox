//! Optional Windows elevated KVM input broker service (`sean-toolbox-kvm-service.exe`).
//!
//! Runs as a `LocalSystem` Windows Service, attaches to the active input
//! desktop (including UAC Secure Desktop and Winlogon lock screen), and serves
//! narrow input injection primitives over an SDDL-protected named pipe
//! (`\\.\pipe\sean-toolbox-kvm-v1`).

#[cfg(not(windows))]
fn main() {
    eprintln!("sean-toolbox-kvm-service is only used on Windows.");
}

#[cfg(windows)]
fn main() {
    if std::env::args().any(|a| a == "--console") {
        if let Err(e) = win_service::run_pipe_server() {
            eprintln!("sean-toolbox-kvm-service: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = win_service::run_as_service() {
        eprintln!("sean-toolbox-kvm-service: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod win_service {
    use std::{
        fs::File,
        io::{BufRead, BufReader, Write},
        os::windows::io::FromRawHandle,
        ptr::{null, null_mut},
        sync::atomic::{AtomicBool, Ordering},
    };
    use toolbox_kvm::{
        MouseButton,
        backend::windows::Win32Injector,
        win_ipc::{
            ElevatedRequest, ElevatedResponse, WINDOWS_KVM_PIPE_NAME, decode_line, encode_line,
        },
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
            LocalFree,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{PIPE_ACCESS_DUPLEX, ReadFile},
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            RemoteDesktop::WTSGetActiveConsoleSessionId,
            Services::{
                RegisterServiceCtrlHandlerW, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_STOP,
                SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
                SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
                StartServiceCtrlDispatcherW,
            },
            StationsAndDesktops::{CloseDesktop, OpenInputDesktop, SetThreadDesktop},
        },
    };

    const SERVICE_NAME: &str = "SeanToolboxKvm";
    /// Restrict named pipe to SYSTEM (SY), Administrators (BA), and Interactive User (IU).
    const PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";
    static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
    static mut STATUS_HANDLE: SERVICE_STATUS_HANDLE = null_mut();

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn run_as_service() -> Result<(), String> {
        let mut name = wide(SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW {
                lpServiceName: name.as_mut_ptr(),
                lpServiceProc: Some(service_main),
            },
            SERVICE_TABLE_ENTRYW {
                lpServiceName: null_mut(),
                lpServiceProc: None,
            },
        ];
        if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
            return Err(format!(
                "StartServiceCtrlDispatcherW failed (code {})",
                unsafe { GetLastError() }
            ));
        }
        Ok(())
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
        let name = wide(SERVICE_NAME);
        unsafe {
            STATUS_HANDLE = RegisterServiceCtrlHandlerW(name.as_ptr(), Some(ctrl_handler));
            report_status(SERVICE_START_PENDING, 0);
            report_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP);
            let _ = run_pipe_server();
            report_status(SERVICE_STOPPED, 0);
        }
    }

    unsafe extern "system" fn ctrl_handler(ctrl: u32) {
        if ctrl == SERVICE_CONTROL_STOP {
            STOP_REQUESTED.store(true, Ordering::Release);
            unsafe {
                report_status(SERVICE_STOPPED, 0);
            }
        }
    }

    unsafe fn report_status(state: u32, controls: u32) {
        if unsafe { STATUS_HANDLE.is_null() } {
            return;
        }
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: controls,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: 0,
        };
        unsafe {
            SetServiceStatus(STATUS_HANDLE, &raw const status);
        }
    }

    fn attach_active_input_desktop() {
        unsafe {
            let desktop = OpenInputDesktop(0, 0, 0x01FF);
            if !desktop.is_null() {
                SetThreadDesktop(desktop);
                CloseDesktop(desktop);
            }
        }
    }

    pub fn run_pipe_server() -> Result<(), String> {
        let pipe_name = wide(WINDOWS_KVM_PIPE_NAME);
        let sddl = wide(PIPE_SDDL);
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut sd,
                null_mut(),
            )
        } == 0
        {
            return Err("failed to build SDDL security descriptor".into());
        }

        while !STOP_REQUESTED.load(Ordering::Acquire) {
            let mut sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let handle: HANDLE = unsafe {
                CreateNamedPipeW(
                    pipe_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    1,
                    65536,
                    65536,
                    0,
                    &raw mut sa,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                unsafe { LocalFree(sd) };
                return Err(format!("CreateNamedPipeW failed: {}", unsafe {
                    GetLastError()
                }));
            }

            let connected = unsafe { ConnectNamedPipe(handle, null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                serve_client(handle);
                unsafe {
                    DisconnectNamedPipe(handle);
                }
            } else {
                unsafe {
                    CloseHandle(handle);
                }
            }
        }
        let _ = ReadFile;
        unsafe { LocalFree(sd) };
        Ok(())
    }

    fn serve_client(handle: HANDLE) {
        let file = unsafe { File::from_raw_handle(handle as _) };
        let Ok(mut writer) = file.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(file);
        let mut injector = Win32Injector::new();
        let mut buf = Vec::new();

        while !STOP_REQUESTED.load(Ordering::Acquire) {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else {
                break;
            };
            if n == 0 {
                break;
            }
            attach_active_input_desktop();
            let resp = match decode_line::<ElevatedRequest>(&buf) {
                Ok(req) => handle_request(&mut injector, req),
                Err(e) => ElevatedResponse::Err { message: e },
            };
            let Ok(out) = encode_line(&resp) else {
                break;
            };
            if writer.write_all(&out).is_err() || writer.flush().is_err() {
                break;
            }
        }
        injector.release_all();
        injector.set_prevent_sleep(false);
    }

    fn handle_request(injector: &mut Win32Injector, req: ElevatedRequest) -> ElevatedResponse {
        match req {
            ElevatedRequest::Ping => ElevatedResponse::Pong {
                elevated: true,
                session_id: unsafe { WTSGetActiveConsoleSessionId() },
            },
            ElevatedRequest::GetDisplays => ElevatedResponse::Displays {
                displays: injector.displays(),
            },
            ElevatedRequest::Enter {
                entry_edge,
                norm_pos_q16,
                ..
            } => {
                injector.enter(entry_edge, norm_pos_q16);
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::Leave => {
                injector.leave();
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::MotionRel { dx_fp16, dy_fp16 } => {
                let leave = injector.motion_rel(dx_fp16, dy_fp16);
                ElevatedResponse::Ok {
                    leave_edge: leave.map(|(e, _)| e),
                    norm_pos_q16: leave.map(|(_, p)| p),
                }
            }
            ElevatedRequest::Button { button, pressed } => {
                if let Some(btn) = MouseButton::from_u8(button) {
                    injector.button(btn, pressed);
                }
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::Scroll { dx_v120, dy_v120 } => {
                injector.scroll(dx_v120, dy_v120);
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::Key {
                usage_page,
                usage,
                pressed,
            } => {
                injector.key(usage_page, usage, pressed);
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::ReleaseAll => {
                injector.release_all();
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::WakeDisplay => {
                injector.wake_display();
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
            ElevatedRequest::SetPreventSleep { active } => {
                injector.set_prevent_sleep(active);
                ElevatedResponse::Ok {
                    leave_edge: None,
                    norm_pos_q16: None,
                }
            }
        }
    }
}
