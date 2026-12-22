//! Optional Windows elevated KVM input broker service (`sean-toolbox-kvm-service.exe`).
//!
//! Runs as a `LocalSystem` Windows Service in Session 0 and spawns a high-priority
//! `--broker` child inside the active console session (Session 1) using a
//! duplicated `LocalSystem` token so input injection seamlessly covers normal
//! apps, Administrator windows, UAC Secure Desktop, and Lock Screen.
//!
//! Uses two unidirectional SDDL-protected binary named pipes for zero-round-trip,
//! zero-allocation input streaming (`\\.\pipe\sean-toolbox-kvm-v1` + `-ev-v1`).

#[cfg(not(windows))]
fn main() {
    eprintln!("sean-toolbox-kvm-service is only used on Windows.");
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--console" || a == "--broker") {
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
        ffi::c_void,
        fs::File,
        io::{BufReader, Write},
        os::windows::io::FromRawHandle,
        ptr::{null, null_mut},
        sync::atomic::{AtomicBool, AtomicPtr, Ordering},
        thread,
        time::Duration,
    };
    use toolbox_kvm::{
        MouseButton,
        backend::windows::{Win32Injector, boost_current_thread_priority, enable_dpi_awareness},
        win_ipc::{
            CMD_MOTION_REL, ElevatedCmd, ElevatedEvt, WINDOWS_KVM_CMD_PIPE, WINDOWS_KVM_EVT_PIPE,
            encode_evt_into, read_cmd,
        },
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
            LocalFree, WAIT_OBJECT_0,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            DuplicateTokenEx, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SecurityIdentification,
            SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID,
            TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary, TokenSessionId,
        },
        Storage::FileSystem::{PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND},
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_TYPE_BYTE, PIPE_WAIT, PeekNamedPipe,
            },
            RemoteDesktop::WTSGetActiveConsoleSessionId,
            Services::{
                RegisterServiceCtrlHandlerW, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_STOP,
                SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
                SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
                SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
            },
            StationsAndDesktops::{
                CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, SetThreadDesktop,
                UOI_NAME,
            },
            Threading::{
                CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, HIGH_PRIORITY_CLASS,
                OpenProcessToken, PROCESS_INFORMATION, STARTUPINFOW, SetPriorityClass,
                TerminateProcess, WaitForSingleObject,
            },
        },
    };

    const SERVICE_NAME: &str = "SeanToolboxKvm";
    /// Restrict named pipes to SYSTEM (SY), Administrators (BA), and Interactive User (IU).
    const PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";
    static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
    static STATUS_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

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
        let handle = unsafe { RegisterServiceCtrlHandlerW(name.as_ptr(), Some(ctrl_handler)) };
        STATUS_HANDLE.store(handle.cast(), Ordering::Release);
        report_status(SERVICE_START_PENDING, 0);
        report_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP);
        run_service_supervisor();
        report_status(SERVICE_STOPPED, 0);
    }

    fn run_service_supervisor() {
        let mut child_proc: HANDLE = null_mut();
        let mut child_session: u32 = 0xFFFF_FFFF;

        while !STOP_REQUESTED.load(Ordering::Acquire) {
            let active_session = unsafe { WTSGetActiveConsoleSessionId() };
            let child_alive = if !child_proc.is_null() {
                unsafe { WaitForSingleObject(child_proc, 0) != WAIT_OBJECT_0 }
            } else {
                false
            };

            if !child_alive || (active_session != 0xFFFF_FFFF && active_session != child_session) {
                if !child_proc.is_null() {
                    unsafe {
                        TerminateProcess(child_proc, 0);
                        WaitForSingleObject(child_proc, 2000);
                        CloseHandle(child_proc);
                    }
                    child_proc = null_mut();
                    child_session = 0xFFFF_FFFF;
                }
                if active_session != 0xFFFF_FFFF
                    && let Ok(proc_handle) = spawn_session_broker(active_session)
                {
                    child_proc = proc_handle;
                    child_session = active_session;
                }
            }
            thread::sleep(Duration::from_millis(400));
        }

        if !child_proc.is_null() {
            unsafe {
                TerminateProcess(child_proc, 0);
                WaitForSingleObject(child_proc, 2000);
                CloseHandle(child_proc);
            }
        }
    }

    fn spawn_session_broker(session_id: u32) -> Result<HANDLE, String> {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let app_w = wide(&exe.to_string_lossy());
        let mut cmd_w = wide(&format!("\"{}\" --broker", exe.display()));
        let mut desktop_w = wide("winsta0\\default");

        let mut cur_tok: HANDLE = null_mut();
        let access = TOKEN_DUPLICATE
            | TOKEN_QUERY
            | TOKEN_ASSIGN_PRIMARY
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_SESSIONID;
        if unsafe { OpenProcessToken(GetCurrentProcess(), access, &raw mut cur_tok) } == 0 {
            return Err(format!("OpenProcessToken failed: {}", unsafe {
                GetLastError()
            }));
        }

        let mut dup_tok: HANDLE = null_mut();
        let dup_ok = unsafe {
            DuplicateTokenEx(
                cur_tok,
                access,
                null(),
                SecurityIdentification,
                TokenPrimary,
                &raw mut dup_tok,
            )
        };
        unsafe { CloseHandle(cur_tok) };
        if dup_ok == 0 {
            return Err(format!("DuplicateTokenEx failed: {}", unsafe {
                GetLastError()
            }));
        }

        let set_ok = unsafe {
            SetTokenInformation(
                dup_tok,
                TokenSessionId,
                (&raw const session_id).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if set_ok == 0 {
            let err = unsafe { GetLastError() };
            unsafe { CloseHandle(dup_tok) };
            return Err(format!("SetTokenInformation(TokenSessionId) failed: {err}"));
        }

        let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = desktop_w.as_mut_ptr();
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        let ok = unsafe {
            CreateProcessAsUserW(
                dup_tok,
                app_w.as_ptr(),
                cmd_w.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW | HIGH_PRIORITY_CLASS,
                null(),
                null(),
                &raw const si,
                &raw mut pi,
            )
        };
        unsafe { CloseHandle(dup_tok) };
        if ok == 0 {
            return Err(format!("CreateProcessAsUserW failed: {}", unsafe {
                GetLastError()
            }));
        }
        unsafe { CloseHandle(pi.hThread) };
        Ok(pi.hProcess)
    }

    unsafe extern "system" fn ctrl_handler(ctrl: u32) {
        if ctrl == SERVICE_CONTROL_STOP {
            STOP_REQUESTED.store(true, Ordering::Release);
            report_status(SERVICE_STOP_PENDING, 0);
        }
    }

    fn report_status(state: u32, controls: u32) {
        let handle: SERVICE_STATUS_HANDLE = STATUS_HANDLE.load(Ordering::Acquire).cast();
        if handle.is_null() {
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
            SetServiceStatus(handle, &raw const status);
        }
    }

    fn desktop_name(desktop: HANDLE) -> Option<String> {
        let mut buf = [0u16; 128];
        let mut needed: u32 = 0;
        let ok = unsafe {
            GetUserObjectInformationW(
                desktop,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<u16>()) as u32,
                &raw mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    fn attach_active_input_desktop(current_name: &mut Option<String>, force: bool) {
        unsafe {
            let desktop = OpenInputDesktop(0, 0, 0x01FF);
            if !desktop.is_null() {
                let name = desktop_name(desktop);
                if (force || name.is_none() || name != *current_name)
                    && SetThreadDesktop(desktop) != 0
                {
                    *current_name = name;
                }
                CloseDesktop(desktop);
            }
        }
    }

    fn create_pipe(name: &[u16], access: u32, sd: PSECURITY_DESCRIPTOR) -> Result<HANDLE, String> {
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                access,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                65536,
                65536,
                0,
                &raw mut sa,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            Err(format!("CreateNamedPipeW failed: {}", unsafe {
                GetLastError()
            }))
        } else {
            Ok(handle)
        }
    }

    pub fn run_pipe_server() -> Result<(), String> {
        enable_dpi_awareness();
        unsafe {
            SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
        }
        boost_current_thread_priority();

        let cmd_name = wide(WINDOWS_KVM_CMD_PIPE);
        let evt_name = wide(WINDOWS_KVM_EVT_PIPE);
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
            let cmd_handle = match create_pipe(&cmd_name, PIPE_ACCESS_INBOUND, sd) {
                Ok(h) => h,
                Err(e) => {
                    unsafe { LocalFree(sd) };
                    return Err(e);
                }
            };
            let evt_handle = match create_pipe(&evt_name, PIPE_ACCESS_OUTBOUND, sd) {
                Ok(h) => h,
                Err(e) => {
                    unsafe {
                        CloseHandle(cmd_handle);
                        LocalFree(sd);
                    }
                    return Err(e);
                }
            };

            let cmd_ok = unsafe { ConnectNamedPipe(cmd_handle, null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if !cmd_ok || STOP_REQUESTED.load(Ordering::Acquire) {
                unsafe {
                    if cmd_ok {
                        DisconnectNamedPipe(cmd_handle);
                    }
                    CloseHandle(cmd_handle);
                    CloseHandle(evt_handle);
                }
                continue;
            }

            let evt_ok = unsafe { ConnectNamedPipe(evt_handle, null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if evt_ok && !STOP_REQUESTED.load(Ordering::Acquire) {
                serve_client(cmd_handle, evt_handle);
            } else {
                unsafe {
                    DisconnectNamedPipe(cmd_handle);
                    if evt_ok {
                        DisconnectNamedPipe(evt_handle);
                    }
                    CloseHandle(cmd_handle);
                    CloseHandle(evt_handle);
                }
            }
        }
        unsafe { LocalFree(sd) };
        Ok(())
    }

    fn pipe_bytes_avail(handle: HANDLE) -> u32 {
        let mut avail: u32 = 0;
        let ok = unsafe {
            PeekNamedPipe(
                handle,
                null_mut(),
                0,
                null_mut(),
                &raw mut avail,
                null_mut(),
            )
        };
        if ok != 0 { avail } else { 0 }
    }

    fn write_evt(writer: &mut File, evt: &ElevatedEvt) -> bool {
        let mut buf = [0u8; 8];
        let n = encode_evt_into(evt, &mut buf);
        writer.write_all(&buf[..n]).is_ok()
    }

    fn serve_client(cmd_handle: HANDLE, evt_handle: HANDLE) {
        let cmd_file = unsafe { File::from_raw_handle(cmd_handle as _) };
        let mut evt_file = unsafe { File::from_raw_handle(evt_handle as _) };
        let mut reader = BufReader::with_capacity(4096, cmd_file);

        let mut current_desktop: Option<String> = None;
        attach_active_input_desktop(&mut current_desktop, true);
        let mut injector = Win32Injector::new();

        while !STOP_REQUESTED.load(Ordering::Acquire) {
            let Ok(cmd) = read_cmd(&mut reader) else {
                break;
            };
            match cmd {
                ElevatedCmd::MotionRel {
                    mut dx_fp16,
                    mut dy_fp16,
                } => {
                    // Coalesce any contiguous MotionRel frames already buffered in
                    // userspace or the kernel pipe before invoking SendInput once.
                    loop {
                        let buffered = reader.buffer();
                        if buffered.first() == Some(&CMD_MOTION_REL) && buffered.len() >= 9 {
                            if let Ok(ElevatedCmd::MotionRel {
                                dx_fp16: x,
                                dy_fp16: y,
                            }) = read_cmd(&mut reader)
                            {
                                dx_fp16 = dx_fp16.saturating_add(x);
                                dy_fp16 = dy_fp16.saturating_add(y);
                                continue;
                            }
                            break;
                        }
                        if buffered.is_empty() && pipe_bytes_avail(cmd_handle) >= 9 {
                            // Peek next byte without blocking: only pull if it is MotionRel.
                            let mut peek = [0u8; 1];
                            let mut read_n: u32 = 0;
                            let ok = unsafe {
                                PeekNamedPipe(
                                    cmd_handle,
                                    peek.as_mut_ptr().cast(),
                                    1,
                                    &raw mut read_n,
                                    null_mut(),
                                    null_mut(),
                                )
                            };
                            if ok != 0
                                && read_n == 1
                                && peek[0] == CMD_MOTION_REL
                                && let Ok(ElevatedCmd::MotionRel {
                                    dx_fp16: x,
                                    dy_fp16: y,
                                }) = read_cmd(&mut reader)
                            {
                                dx_fp16 = dx_fp16.saturating_add(x);
                                dy_fp16 = dy_fp16.saturating_add(y);
                                continue;
                            }
                        }
                        break;
                    }
                    let motion = injector.motion_rel(dx_fp16, dy_fp16);
                    if !motion.cursor_ok {
                        attach_active_input_desktop(&mut current_desktop, true);
                        let _ = injector.replay_cursor();
                    }
                    let mut evt_ok = true;
                    for (exit_edge, norm_pos_q16) in
                        motion.leaves.into_iter().take(motion.leaf_count).flatten()
                    {
                        if !write_evt(
                            &mut evt_file,
                            &ElevatedEvt::LeaveRequested {
                                exit_edge,
                                norm_pos_q16,
                            },
                        ) {
                            evt_ok = false;
                            break;
                        }
                    }
                    if !evt_ok {
                        break;
                    }
                }
                ElevatedCmd::Button { button, pressed } => {
                    if let Some(btn) = MouseButton::from_u8(button)
                        && !injector.button(btn, pressed)
                    {
                        attach_active_input_desktop(&mut current_desktop, true);
                        let _ = injector.button(btn, pressed);
                    }
                }
                ElevatedCmd::Scroll { dx_v120, dy_v120 } => {
                    if !injector.scroll(dx_v120, dy_v120) {
                        attach_active_input_desktop(&mut current_desktop, true);
                        let _ = injector.scroll(dx_v120, dy_v120);
                    }
                }
                ElevatedCmd::Key {
                    usage_page,
                    usage,
                    pressed,
                } => {
                    if !injector.key(usage_page, usage, pressed) {
                        attach_active_input_desktop(&mut current_desktop, true);
                        let _ = injector.key(usage_page, usage, pressed);
                    }
                }
                ElevatedCmd::Enter {
                    entry_edge,
                    norm_pos_q16,
                    ..
                } => {
                    attach_active_input_desktop(&mut current_desktop, false);
                    if !injector.enter(entry_edge, norm_pos_q16) {
                        attach_active_input_desktop(&mut current_desktop, true);
                        let _ = injector.enter(entry_edge, norm_pos_q16);
                    }
                }
                ElevatedCmd::Leave => {
                    attach_active_input_desktop(&mut current_desktop, false);
                    injector.leave();
                }
                ElevatedCmd::ReleaseAll => {
                    injector.release_all();
                }
                ElevatedCmd::WakeDisplay => {
                    attach_active_input_desktop(&mut current_desktop, false);
                    injector.wake_display();
                }
                ElevatedCmd::SetPreventSleep { active } => {
                    injector.set_prevent_sleep(active);
                }
                ElevatedCmd::Ping => {
                    attach_active_input_desktop(&mut current_desktop, false);
                    let evt = ElevatedEvt::Pong {
                        elevated: true,
                        session_id: unsafe { WTSGetActiveConsoleSessionId() },
                    };
                    if !write_evt(&mut evt_file, &evt) {
                        break;
                    }
                }
            }
        }
        injector.release_all();
        injector.set_prevent_sleep(false);
        unsafe {
            DisconnectNamedPipe(cmd_handle);
            DisconnectNamedPipe(evt_handle);
        }
        drop(reader);
        drop(evt_file);
    }
}
