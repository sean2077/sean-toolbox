//! Windows KVM backend: default user-mode Win32 capture/injection (zero UAC)
//! plus optional delegation to `sean-toolbox-kvm-service.exe` over an
//! SDDL-protected named pipe for Admin windows, UAC Secure Desktop & lock screen.

use crate::backend::{
    CaptureBackend, CaptureEvent, EmulateBackend, EmulateEvent, PlatformCapabilities,
};
use crate::hid::{
    hid_to_win32_consumer_vk, hid_to_win32_scancode, win32_scancode_to_hid,
    win32_vk_to_consumer_hid,
};
use crate::protocol::{DisplayRect, Edge, MouseButton, f64_to_fp16, fp16_to_f64};
use crate::topology::{
    EdgeSegment, norm_q16_to_position, position_to_norm_q16, primary_display_center,
};
use crate::win_ipc::{
    ElevatedRequest, ElevatedResponse, WINDOWS_KVM_PIPE_NAME, decode_line, encode_line,
};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    mem::size_of,
    ptr::null_mut,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{BOOL, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    System::{
        LibraryLoader::GetModuleHandleW,
        Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
        Threading::GetCurrentThreadId,
    },
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
            MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
            MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
        },
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, HHOOK, KBDLLHOOKSTRUCT,
            LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED, MONITORINFOF_PRIMARY, MSG,
            MSLLHOOKSTRUCT, PostThreadMessageW, SetCursorPos, SetWindowsHookExW, TranslateMessage,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
            WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
            WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
        },
    },
};

pub fn query_windows_displays() -> Vec<DisplayRect> {
    unsafe extern "system" fn enum_proc(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(data as *mut Vec<DisplayRect>) };
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info.monitorInfo).cast()) } != 0 {
            let rc = info.monitorInfo.rcMonitor;
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..end]);
            let width = (rc.right - rc.left).max(1) as u32;
            let height = (rc.bottom - rc.top).max(1) as u32;
            list.push(DisplayRect {
                name: if name.is_empty() {
                    format!("DISPLAY{}", list.len() + 1)
                } else {
                    name
                },
                x: rc.left,
                y: rc.top,
                width,
                height,
                scale_pct: 100,
                primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
            });
        }
        1
    }

    let mut displays = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null_mut(),
            Some(enum_proc),
            (&raw mut displays) as LPARAM,
        );
    }
    if displays.is_empty() {
        displays.push(DisplayRect {
            name: "DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_pct: 100,
            primary: true,
        });
    }
    displays
}

fn set_win_prevent_sleep(active: bool) {
    let flags = if active {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe {
        SetThreadExecutionState(flags);
    }
}

// ---------------------------------------------------------------------------
// Direct Win32 Input Injector (shared by user-mode backend & elevated service)

pub struct Win32Injector {
    displays: Vec<DisplayRect>,
    cursor_x: f64,
    cursor_y: f64,
    pressed_keys: HashSet<(u8, u16)>,
    pressed_buttons: HashSet<MouseButton>,
}

impl Win32Injector {
    pub fn new() -> Self {
        let displays = query_windows_displays();
        let (cx, cy) = primary_display_center(&displays);
        Self {
            displays,
            cursor_x: f64::from(cx),
            cursor_y: f64::from(cy),
            pressed_keys: HashSet::new(),
            pressed_buttons: HashSet::new(),
        }
    }

    pub fn displays(&mut self) -> Vec<DisplayRect> {
        self.displays = query_windows_displays();
        self.displays.clone()
    }

    fn bounds(&self) -> (i32, i32, i32, i32) {
        let min_x = self.displays.iter().map(|d| d.x).min().unwrap_or(0);
        let min_y = self.displays.iter().map(|d| d.y).min().unwrap_or(0);
        let max_x = self.displays.iter().map(|d| d.right()).max().unwrap_or(1) - 1;
        let max_y = self.displays.iter().map(|d| d.bottom()).max().unwrap_or(1) - 1;
        (min_x, min_y, max_x.max(min_x), max_y.max(min_y))
    }

    pub fn enter(&mut self, entry_edge: Edge, norm_pos_q16: u16) {
        self.displays = query_windows_displays();
        let (x, y) = norm_q16_to_position(&self.displays, entry_edge, None, norm_pos_q16);
        self.cursor_x = f64::from(x);
        self.cursor_y = f64::from(y);
        unsafe {
            SetCursorPos(x, y);
        }
    }

    pub fn leave(&mut self) {
        self.release_all();
    }

    /// Returns `Some((exit_edge, norm_pos_q16))` when the pointer hits an outer edge.
    pub fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Option<(Edge, u16)> {
        let mut pt = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&raw mut pt) } != 0 {
            self.cursor_x = f64::from(pt.x);
            self.cursor_y = f64::from(pt.y);
        }
        let dx = fp16_to_f64(dx_fp16);
        let dy = fp16_to_f64(dy_fp16);
        let nx = self.cursor_x + dx;
        let ny = self.cursor_y + dy;
        let (min_x, min_y, max_x, max_y) = self.bounds();

        let exit = if nx < f64::from(min_x) {
            Some(Edge::Left)
        } else if nx > f64::from(max_x) {
            Some(Edge::Right)
        } else if ny < f64::from(min_y) {
            Some(Edge::Top)
        } else if ny > f64::from(max_y) {
            Some(Edge::Bottom)
        } else {
            None
        };

        let clamped_x = nx.clamp(f64::from(min_x), f64::from(max_x));
        let clamped_y = ny.clamp(f64::from(min_y), f64::from(max_y));
        self.cursor_x = clamped_x;
        self.cursor_y = clamped_y;

        let step_dx = dx.round() as i32;
        let step_dy = dy.round() as i32;
        if step_dx != 0 || step_dy != 0 {
            send_mouse_input(MOUSEINPUT {
                dx: step_dx,
                dy: step_dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            });
        }

        exit.map(|edge| {
            let norm = position_to_norm_q16(
                &self.displays,
                edge,
                None,
                clamped_x.round() as i32,
                clamped_y.round() as i32,
            );
            (edge, norm)
        })
    }

    pub fn button(&mut self, button: MouseButton, pressed: bool) {
        if pressed {
            self.pressed_buttons.insert(button);
        } else {
            self.pressed_buttons.remove(&button);
        }
        let (flags, data) = match (button, pressed) {
            (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
            (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (MouseButton::Back, true) => (MOUSEEVENTF_XDOWN, u32::from(XBUTTON1)),
            (MouseButton::Back, false) => (MOUSEEVENTF_XUP, u32::from(XBUTTON1)),
            (MouseButton::Forward, true) => (MOUSEEVENTF_XDOWN, u32::from(XBUTTON2)),
            (MouseButton::Forward, false) => (MOUSEEVENTF_XUP, u32::from(XBUTTON2)),
        };
        send_mouse_input(MOUSEINPUT {
            dx: 0,
            dy: 0,
            mouseData: data,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: 0,
        });
    }

    pub fn scroll(&self, dx_v120: i32, dy_v120: i32) {
        if dy_v120 != 0 {
            send_mouse_input(MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: dy_v120 as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            });
        }
        if dx_v120 != 0 {
            send_mouse_input(MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: dx_v120 as u32,
                dwFlags: MOUSEEVENTF_HWHEEL,
                time: 0,
                dwExtraInfo: 0,
            });
        }
    }

    pub fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) {
        if pressed {
            self.pressed_keys.insert((usage_page, usage));
        } else {
            self.pressed_keys.remove(&(usage_page, usage));
        }
        if let Some((scan, extended)) = hid_to_win32_scancode(usage_page, usage) {
            let mut flags = KEYEVENTF_SCANCODE;
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !pressed {
                flags |= KEYEVENTF_KEYUP;
            }
            send_key_input(KEYBDINPUT {
                wVk: 0,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            });
        } else if let Some(vk) = hid_to_win32_consumer_vk(usage_page, usage) {
            let flags = if pressed { 0 } else { KEYEVENTF_KEYUP };
            send_key_input(KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            });
        }
    }

    pub fn release_all(&mut self) {
        let keys: Vec<(u8, u16)> = self.pressed_keys.drain().collect();
        for (page, usage) in keys {
            self.key(page, usage, false);
        }
        let buttons: Vec<MouseButton> = self.pressed_buttons.drain().collect();
        for btn in buttons {
            self.button(btn, false);
        }
    }

    pub fn wake_display(&self) {
        send_mouse_input(MOUSEINPUT {
            dx: 0,
            dy: 0,
            mouseData: 0,
            dwFlags: MOUSEEVENTF_MOVE,
            time: 0,
            dwExtraInfo: 0,
        });
    }

    pub fn set_prevent_sleep(&self, active: bool) {
        set_win_prevent_sleep(active);
    }
}

impl Default for Win32Injector {
    fn default() -> Self {
        Self::new()
    }
}

fn send_mouse_input(mi: MOUSEINPUT) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi },
    };
    unsafe {
        SendInput(1, &raw const input, size_of::<INPUT>() as i32);
    }
}

fn send_key_input(ki: KEYBDINPUT) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    };
    unsafe {
        SendInput(1, &raw const input, size_of::<INPUT>() as i32);
    }
}

// ---------------------------------------------------------------------------
// Optional Elevated Service Pipe Client

struct ElevatedPipeClient {
    reader: BufReader<File>,
    writer: File,
}

impl ElevatedPipeClient {
    fn connect() -> Result<Self, String> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(WINDOWS_KVM_PIPE_NAME)
            .map_err(|e| format!("open elevated KVM pipe: {e}"))?;
        let writer = file.try_clone().map_err(|e| e.to_string())?;
        let mut client = Self {
            reader: BufReader::new(file),
            writer,
        };
        match client.call(&ElevatedRequest::Ping)? {
            ElevatedResponse::Pong { elevated: true, .. } => Ok(client),
            _ => Err("elevated KVM service did not confirm elevation".into()),
        }
    }

    fn call(&mut self, req: &ElevatedRequest) -> Result<ElevatedResponse, String> {
        let line = encode_line(req)?;
        self.writer
            .write_all(&line)
            .and_then(|()| self.writer.flush())
            .map_err(|e| format!("write elevated pipe: {e}"))?;
        let mut resp = Vec::new();
        let n = self
            .reader
            .read_until(b'\n', &mut resp)
            .map_err(|e| format!("read elevated pipe: {e}"))?;
        if n == 0 {
            return Err("elevated KVM service closed pipe".into());
        }
        decode_line(&resp)
    }
}

// ---------------------------------------------------------------------------
// Windows Emulate Backend (Client)

pub struct WindowsEmulateBackend {
    prefer_elevated: bool,
    pipe: Option<ElevatedPipeClient>,
    local: Win32Injector,
    events: Option<Sender<EmulateEvent>>,
}

impl WindowsEmulateBackend {
    pub fn new(prefer_elevated: bool) -> Result<Self, String> {
        let pipe = if prefer_elevated {
            ElevatedPipeClient::connect().ok()
        } else {
            None
        };
        Ok(Self {
            prefer_elevated,
            pipe,
            local: Win32Injector::new(),
            events: None,
        })
    }

    fn send_elevated(&mut self, req: ElevatedRequest) -> Option<ElevatedResponse> {
        if let Some(pipe) = self.pipe.as_mut() {
            match pipe.call(&req) {
                Ok(resp) => return Some(resp),
                Err(_) => {
                    self.pipe = None;
                }
            }
        }
        None
    }
}

impl EmulateBackend for WindowsEmulateBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let elevated = self.pipe.is_some();
        PlatformCapabilities {
            backend_name: if elevated {
                "windows-service".into()
            } else {
                "windows-usermode".into()
            },
            elevated_service: elevated,
            permission_ok: true,
            permission_hint: if self.prefer_elevated && !elevated {
                Some("提权服务未运行，已降级为用户态（管理员窗口/UAC 不可操作）".into())
            } else {
                None
            },
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        query_windows_displays()
    }

    fn start(&mut self, events: Sender<EmulateEvent>) -> Result<(), String> {
        self.events = Some(events);
        Ok(())
    }

    fn enter(&mut self, entry_edge: Edge, norm_pos_q16: u16, lock_state: u8) -> Result<(), String> {
        if self
            .send_elevated(ElevatedRequest::Enter {
                entry_edge,
                norm_pos_q16,
                lock_state,
            })
            .is_some()
        {
            return Ok(());
        }
        self.local.enter(entry_edge, norm_pos_q16);
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        if self.send_elevated(ElevatedRequest::Leave).is_some() {
            return Ok(());
        }
        self.local.leave();
        Ok(())
    }

    fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Result<(), String> {
        if let Some(ElevatedResponse::Ok {
            leave_edge: Some(exit_edge),
            norm_pos_q16: Some(norm_pos_q16),
        }) = self.send_elevated(ElevatedRequest::MotionRel { dx_fp16, dy_fp16 })
        {
            if let Some(tx) = &self.events {
                let _ = tx.send(EmulateEvent::LeaveRequested {
                    exit_edge,
                    norm_pos_q16,
                });
            }
            return Ok(());
        }
        if self.pipe.is_some() {
            return Ok(());
        }
        if let Some((exit_edge, norm_pos_q16)) = self.local.motion_rel(dx_fp16, dy_fp16)
            && let Some(tx) = &self.events
        {
            let _ = tx.send(EmulateEvent::LeaveRequested {
                exit_edge,
                norm_pos_q16,
            });
        }
        Ok(())
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String> {
        if self
            .send_elevated(ElevatedRequest::Button {
                button: button as u8,
                pressed,
            })
            .is_some()
        {
            return Ok(());
        }
        self.local.button(button, pressed);
        Ok(())
    }

    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String> {
        if self
            .send_elevated(ElevatedRequest::Scroll { dx_v120, dy_v120 })
            .is_some()
        {
            return Ok(());
        }
        self.local.scroll(dx_v120, dy_v120);
        Ok(())
    }

    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String> {
        if self
            .send_elevated(ElevatedRequest::Key {
                usage_page,
                usage,
                pressed,
            })
            .is_some()
        {
            return Ok(());
        }
        self.local.key(usage_page, usage, pressed);
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), String> {
        if self.send_elevated(ElevatedRequest::ReleaseAll).is_some() {
            return Ok(());
        }
        self.local.release_all();
        Ok(())
    }

    fn wake_display(&mut self) {
        if self.send_elevated(ElevatedRequest::WakeDisplay).is_none() {
            self.local.wake_display();
        }
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        if self
            .send_elevated(ElevatedRequest::SetPreventSleep { active })
            .is_none()
        {
            self.local.set_prevent_sleep(active);
        }
    }

    fn stop(&mut self) {
        let _ = self.release_all();
        self.set_prevent_sleep(false);
        self.pipe = None;
    }
}

// ---------------------------------------------------------------------------
// Windows Capture Backend (Hub) via Low-Level Mouse & Keyboard Hooks

struct HookShared {
    displays: Mutex<Vec<DisplayRect>>,
    barriers: Mutex<Vec<EdgeSegment>>,
    events: Mutex<Option<Sender<CaptureEvent>>>,
    captured: AtomicBool,
    center: Mutex<(i32, i32)>,
}

static HOOK_STATE: OnceLock<Arc<HookShared>> = OnceLock::new();

fn hook_state() -> &'static Arc<HookShared> {
    HOOK_STATE.get_or_init(|| {
        let displays = query_windows_displays();
        let center = primary_display_center(&displays);
        Arc::new(HookShared {
            displays: Mutex::new(displays),
            barriers: Mutex::new(Vec::new()),
            events: Mutex::new(None),
            captured: AtomicBool::new(false),
            center: Mutex::new(center),
        })
    })
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        if (info.flags & LLMHF_INJECTED) != 0 {
            return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
        }
        let state = hook_state();
        let msg = wparam as u32;
        if state.captured.load(Ordering::Acquire) {
            if let Some(tx) = state.events.lock().unwrap().as_ref() {
                match msg {
                    WM_MOUSEMOVE => {
                        let center = *state.center.lock().unwrap();
                        let dx = info.pt.x - center.0;
                        let dy = info.pt.y - center.1;
                        if dx != 0 || dy != 0 {
                            let _ = tx.send(CaptureEvent::PointerMotionRel {
                                dx_fp16: f64_to_fp16(f64::from(dx)),
                                dy_fp16: f64_to_fp16(f64::from(dy)),
                            });
                            unsafe {
                                SetCursorPos(center.0, center.1);
                            }
                        }
                    }
                    WM_LBUTTONDOWN => {
                        let _ = tx.send(CaptureEvent::PointerButton {
                            button: MouseButton::Left,
                            pressed: true,
                        });
                    }
                    WM_LBUTTONUP => {
                        let _ = tx.send(CaptureEvent::PointerButton {
                            button: MouseButton::Left,
                            pressed: false,
                        });
                    }
                    WM_RBUTTONDOWN => {
                        let _ = tx.send(CaptureEvent::PointerButton {
                            button: MouseButton::Right,
                            pressed: true,
                        });
                    }
                    WM_RBUTTONUP => {
                        let _ = tx.send(CaptureEvent::PointerButton {
                            button: MouseButton::Right,
                            pressed: false,
                        });
                    }
                    WM_MBUTTONDOWN => {
                        let _ = tx.send(CaptureEvent::PointerButton {
                            button: MouseButton::Middle,
                            pressed: true,
                        });
                    }
                    WM_MBUTTONUP => {
                        let _ = tx.send(CaptureEvent::PointerButton {
                            button: MouseButton::Middle,
                            pressed: false,
                        });
                    }
                    WM_XBUTTONDOWN | WM_XBUTTONUP => {
                        let xbtn = ((info.mouseData >> 16) & 0xFFFF) as u16;
                        let btn = match xbtn {
                            XBUTTON1 => Some(MouseButton::Back),
                            XBUTTON2 => Some(MouseButton::Forward),
                            _ => None,
                        };
                        if let Some(button) = btn {
                            let _ = tx.send(CaptureEvent::PointerButton {
                                button,
                                pressed: msg == WM_XBUTTONDOWN,
                            });
                        }
                    }
                    WM_MOUSEWHEEL => {
                        let delta = ((info.mouseData >> 16) as u16) as i16;
                        let _ = tx.send(CaptureEvent::PointerScroll {
                            dx_v120: 0,
                            dy_v120: i32::from(delta),
                        });
                    }
                    WM_MOUSEHWHEEL => {
                        let delta = ((info.mouseData >> 16) as u16) as i16;
                        let _ = tx.send(CaptureEvent::PointerScroll {
                            dx_v120: i32::from(delta),
                            dy_v120: 0,
                        });
                    }
                    _ => {}
                }
            }
            return 1;
        } else if msg == WM_MOUSEMOVE {
            let hit = {
                let barriers = state.barriers.lock().unwrap();
                barriers
                    .iter()
                    .find(|seg| match seg.edge {
                        Edge::Left => {
                            info.pt.x <= seg.x1 && info.pt.y >= seg.y1 && info.pt.y <= seg.y2
                        }
                        Edge::Right => {
                            info.pt.x >= seg.x1 - 1 && info.pt.y >= seg.y1 && info.pt.y <= seg.y2
                        }
                        Edge::Top => {
                            info.pt.y <= seg.y1 && info.pt.x >= seg.x1 && info.pt.x <= seg.x2
                        }
                        Edge::Bottom => {
                            info.pt.y >= seg.y1 - 1 && info.pt.x >= seg.x1 && info.pt.x <= seg.x2
                        }
                    })
                    .copied()
            };
            if let Some(seg) = hit {
                let displays = state.displays.lock().unwrap().clone();
                let norm = position_to_norm_q16(&displays, seg.edge, None, info.pt.x, info.pt.y);
                let center = primary_display_center(&displays);
                *state.center.lock().unwrap() = center;
                state.captured.store(true, Ordering::Release);
                unsafe {
                    SetCursorPos(center.0, center.1);
                }
                if let Some(tx) = state.events.lock().unwrap().as_ref() {
                    let _ = tx.send(CaptureEvent::EdgeCrossed {
                        edge: seg.edge,
                        norm_pos_q16: norm,
                        lock_state: 0,
                    });
                }
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let state = hook_state();
        if state.captured.load(Ordering::Acquire) {
            let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if (info.flags & LLKHF_INJECTED) == 0 {
                let msg = wparam as u32;
                let pressed = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                let released = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
                if pressed || released {
                    let extended = (info.flags & LLKHF_EXTENDED) != 0;
                    let hid = win32_scancode_to_hid(info.scanCode as u16, extended)
                        .or_else(|| win32_vk_to_consumer_hid(info.vkCode as u16));
                    if let Some((page, usage)) = hid
                        && let Some(tx) = state.events.lock().unwrap().as_ref()
                    {
                        let _ = tx.send(CaptureEvent::KeyEvent {
                            usage_page: page,
                            usage,
                            pressed,
                        });
                    }
                }
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

pub struct WindowsCaptureBackend {
    thread_id: Arc<Mutex<Option<u32>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl WindowsCaptureBackend {
    pub fn new() -> Result<Self, String> {
        let displays = query_windows_displays();
        *hook_state().displays.lock().unwrap() = displays;
        Ok(Self {
            thread_id: Arc::new(Mutex::new(None)),
            thread: None,
        })
    }
}

impl CaptureBackend for WindowsCaptureBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "windows-hooks".into(),
            elevated_service: false,
            permission_ok: true,
            permission_hint: None,
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        let displays = query_windows_displays();
        *hook_state().displays.lock().unwrap() = displays.clone();
        displays
    }

    fn start(&mut self, events: Sender<CaptureEvent>) -> Result<(), String> {
        *hook_state().events.lock().unwrap() = Some(events);
        let tid_slot = self.thread_id.clone();
        let handle = thread::Builder::new()
            .name("kvm-win32-hooks".into())
            .spawn(move || unsafe {
                *tid_slot.lock().unwrap() = Some(GetCurrentThreadId());
                let hmod = GetModuleHandleW(null_mut());
                let mouse_hook: HHOOK =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), hmod, 0);
                let kbd_hook: HHOOK =
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0);
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
                if !mouse_hook.is_null() {
                    UnhookWindowsHookEx(mouse_hook);
                }
                if !kbd_hook.is_null() {
                    UnhookWindowsHookEx(kbd_hook);
                }
            })
            .map_err(|e| format!("spawn Win32 hook thread: {e}"))?;
        self.thread = Some(handle);
        Ok(())
    }

    fn set_barriers(&mut self, barriers: Vec<EdgeSegment>) -> Result<(), String> {
        *hook_state().barriers.lock().unwrap() = barriers;
        Ok(())
    }

    fn begin_capture(&mut self) -> Result<(), String> {
        let displays = self.displays();
        let center = primary_display_center(&displays);
        *hook_state().center.lock().unwrap() = center;
        hook_state().captured.store(true, Ordering::Release);
        unsafe {
            SetCursorPos(center.0, center.1);
        }
        Ok(())
    }

    fn release_capture(&mut self, warp_x: i32, warp_y: i32) -> Result<(), String> {
        hook_state().captured.store(false, Ordering::Release);
        unsafe {
            SetCursorPos(warp_x, warp_y);
        }
        Ok(())
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        set_win_prevent_sleep(active);
    }

    fn stop(&mut self) {
        hook_state().captured.store(false, Ordering::Release);
        *hook_state().events.lock().unwrap() = None;
        if let Some(tid) = self.thread_id.lock().unwrap().take() {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        set_win_prevent_sleep(false);
    }
}
