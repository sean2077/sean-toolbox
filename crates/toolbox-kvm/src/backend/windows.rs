//! Windows KVM backend: default user-mode Win32 capture/injection (zero UAC)
//! plus optional delegation to `sean-toolbox-kvm-service.exe` over an
//! SDDL-protected named pipe for Admin windows, UAC Secure Desktop & lock screen.

use crate::backend::{
    CaptureBackend, CaptureEvent, EmulateBackend, EmulateEvent, PlatformCapabilities,
};
use crate::hid::{
    HID_KEY_PAUSE, USAGE_PAGE_KEYBOARD, hid_to_win32_consumer_vk, hid_to_win32_scancode,
    hid_to_win32_vk_override, win32_scancode_to_hid, win32_vk_to_consumer_hid,
};
use crate::protocol::{DisplayRect, Edge, MouseButton, f64_to_fp16, fp16_to_f64};
use crate::topology::{
    EdgeSegment, clamp_to_displays, detect_exit_edges, norm_q16_to_position,
    pixel_to_virtual_desktop_abs, position_to_norm_q16, primary_display_center,
};
use crate::win_ipc::{
    ElevatedCmd, ElevatedEvt, WINDOWS_KVM_CMD_PIPE, WINDOWS_KVM_EVT_PIPE, encode_cmd_into, read_evt,
};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{BufReader, Write},
    mem::size_of,
    ptr::null_mut,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
            },
            Threading::{
                ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentThread,
                GetCurrentThreadId, GetPriorityClass, HIGH_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
                SetPriorityClass, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
            },
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
                SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
                KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE,
                MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
                MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
                MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
                MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
                VK_LBUTTON, VK_MBUTTON, VK_PAUSE, VK_RBUTTON,
            },
            WindowsAndMessaging::{
                CURSOR_SHOWING, CURSORINFO, CallNextHookEx, DispatchMessageW, GetCursorInfo,
                GetCursorPos, GetMessageW, GetSystemMetrics, HHOOK, KBDLLHOOKSTRUCT,
                LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED, MONITORINFOF_PRIMARY, MSG,
                MSLLHOOKSTRUCT, PostThreadMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
                SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED,
                SetCursorPos, SetProcessDPIAware, SetWindowsHookExW, SystemParametersInfoW,
                TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
                WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
                WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
                WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
            },
        },
    },
    core::BOOL,
};

pub fn enable_dpi_awareness() {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            SetProcessDPIAware();
        }
    }
}

/// Elevate the process class to at least `ABOVE_NORMAL_PRIORITY_CLASS`
/// (preserving `HIGH`/`REALTIME`) and boost the current thread to
/// `THREAD_PRIORITY_HIGHEST` so foreground window creation/repaint bursts or
/// Task Scheduler `BelowNormal` defaults never preempt KVM input delivery.
pub fn boost_current_thread_priority() {
    static PROCESS_BOOST: std::sync::Once = std::sync::Once::new();
    PROCESS_BOOST.call_once(|| unsafe {
        let proc = GetCurrentProcess();
        let class = GetPriorityClass(proc);
        if class != HIGH_PRIORITY_CLASS && class != REALTIME_PRIORITY_CLASS {
            SetPriorityClass(proc, ABOVE_NORMAL_PRIORITY_CLASS);
        }
    });
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

fn monitor_scale_pct(monitor: HMONITOR) -> u16 {
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let hr =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    if hr == 0 && (48..=480).contains(&dpi_x) {
        ((dpi_x * 100 + 48) / 96) as u16
    } else {
        100
    }
}

fn scale_factor_at(displays: &[DisplayRect], x: f64, y: f64) -> f64 {
    let xi = x.round() as i32;
    let yi = y.round() as i32;
    let pct = displays
        .iter()
        .find(|d| xi >= d.x && xi < d.right() && yi >= d.y && yi < d.bottom())
        .or_else(|| displays.iter().find(|d| d.primary))
        .or_else(|| displays.first())
        .map(|d| d.scale_pct)
        .unwrap_or(100);
    (f64::from(pct) / 100.0).clamp(0.5, 4.0)
}

fn query_windows_displays_raw() -> Vec<DisplayRect> {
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
                scale_pct: monitor_scale_pct(monitor),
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
    displays
}

pub fn query_windows_displays() -> Vec<DisplayRect> {
    let mut displays = query_windows_displays_raw();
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

fn query_virtual_screen_metrics() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// Query Windows cursor state via `GetCursorInfo`. Returns `Some((flags, has_cursor_handle))`.
/// `flags == 0` means hidden (e.g. `SPI_GETMOUSEVANISH`), `flags == CURSOR_SUPPRESSED (2)`
/// means suppressed by Windows 11 touch/no-mouse policy, and `has_cursor_handle == false`
/// means the foreground window hid the pointer via `SetCursor(NULL)`.
fn query_cursor_visibility() -> Option<(u32, bool)> {
    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        flags: 0,
        hCursor: null_mut(),
        ptScreenPos: POINT { x: 0, y: 0 },
    };
    if unsafe { GetCursorInfo(&raw mut ci) } != 0 {
        Some((ci.flags, !ci.hCursor.is_null()))
    } else {
        None
    }
}

fn is_cursor_showing_flag() -> bool {
    matches!(query_cursor_visibility(), Some((flags, _)) if (flags & CURSOR_SHOWING) != 0)
}

fn is_cursor_fully_visible() -> bool {
    matches!(query_cursor_visibility(), Some((flags, true)) if (flags & CURSOR_SHOWING) != 0)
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

/// Query the local Windows user's keyboard repeat delay and repeat interval
/// (`SPI_GETKEYBOARDDELAY` = 250..1000ms, `SPI_GETKEYBOARDSPEED` = 2.5..30 Hz).
fn query_windows_key_repeat() -> (Duration, Duration) {
    let mut delay_code: u32 = 1; // default 500ms
    let mut speed_code: u32 = 31; // default ~30 Hz (33ms)
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETKEYBOARDDELAY, 0, (&raw mut delay_code).cast(), 0);
        let _ = SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, (&raw mut speed_code).cast(), 0);
    }
    let delay_ms = u64::from(delay_code.min(3) + 1) * 250;
    let hz = 2.5 + f64::from(speed_code.min(31)) * (27.5 / 31.0);
    let interval_ms = (1000.0 / hz).round().clamp(30.0, 400.0) as u64;
    (
        Duration::from_millis(delay_ms),
        Duration::from_millis(interval_ms),
    )
}

// ---------------------------------------------------------------------------
// Direct Win32 Input Injector (shared by user-mode backend & elevated service)

/// Idle gap after the last injected motion before resyncing `cursor_x/y` from
/// `GetCursorPos()`, avoiding rubber-banding against in-flight `SendInput`
/// packets queued in `RawInputThread` while still picking up local mouse moves.
const OS_CURSOR_SYNC_IDLE: Duration = Duration::from_millis(50);
/// Closed-loop interval for polling `GetCursorInfo()` during motion so cursor
/// suppression (`CURSOR_SUPPRESSED`) or local keyboard `SPI_GETMOUSEVANISH` is
/// detected and un-hidden immediately even when typing happened on the local PC.
const CURSOR_VISIBILITY_CHECK_INTERVAL: Duration = Duration::from_millis(50);
/// Suppress accidental bounce-back out the entry edge during the first 120ms.
const ENTRY_EDGE_GRACE: Duration = Duration::from_millis(120);
/// Retry interval for reconnecting to the elevated Windows KVM service.
const ELEVATED_RECONNECT_INTERVAL: Duration = Duration::from_secs(3);

fn motion_scale_at(displays: &[DisplayRect], x: f64, y: f64) -> f64 {
    // Windows does not linearly multiply physical mouse counts by display DPI;
    // using `sqrt(scale_pct / 100.0)` gives 1.0× at 100%, ~1.22× at 150%, and
    // ~1.41× at 200% (e.g. 2880px @ 200% ≈ 2036 logical units, matching a 1440p
    // @ 125% Hub desktop 1:1 without feeling overly fast).
    scale_factor_at(displays, x, y).sqrt()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MotionResult {
    pub leaves: [Option<(Edge, u16)>; 2],
    pub leaf_count: usize,
    pub cursor_ok: bool,
}

pub struct Win32Injector {
    displays: Vec<DisplayRect>,
    cached_bounds: (i32, i32, i32, i32),
    cached_virtual_metrics: (i32, i32, i32, i32),
    cursor_x: f64,
    cursor_y: f64,
    last_committed: Option<(i32, i32)>,
    last_motion_at: Option<Instant>,
    entry_guard: Option<(Edge, Instant)>,
    pressed_keys: HashSet<(u8, u16)>,
    pressed_buttons: HashSet<MouseButton>,
    need_unvanish: bool,
    cursor_wake_needed: bool,
    last_visibility_check: Instant,
}

fn compute_bounds(displays: &[DisplayRect]) -> (i32, i32, i32, i32) {
    let min_x = displays.iter().map(|d| d.x).min().unwrap_or(0);
    let min_y = displays.iter().map(|d| d.y).min().unwrap_or(0);
    let max_x = displays.iter().map(|d| d.right()).max().unwrap_or(1) - 1;
    let max_y = displays.iter().map(|d| d.bottom()).max().unwrap_or(1) - 1;
    (min_x, min_y, max_x.max(min_x), max_y.max(min_y))
}

impl Win32Injector {
    pub fn new() -> Self {
        enable_dpi_awareness();
        let displays = query_windows_displays();
        let cached_bounds = compute_bounds(&displays);
        let cached_virtual_metrics = query_virtual_screen_metrics();
        let (cx, cy) = primary_display_center(&displays);
        let now = Instant::now();
        Self {
            displays,
            cached_bounds,
            cached_virtual_metrics,
            cursor_x: f64::from(cx),
            cursor_y: f64::from(cy),
            last_committed: None,
            last_motion_at: None,
            entry_guard: None,
            pressed_keys: HashSet::new(),
            pressed_buttons: HashSet::new(),
            need_unvanish: false,
            cursor_wake_needed: false,
            last_visibility_check: now,
        }
    }

    fn refresh_displays(&mut self) {
        self.cached_virtual_metrics = query_virtual_screen_metrics();
        let raw = query_windows_displays_raw();
        if !raw.is_empty() {
            self.cached_bounds = compute_bounds(&raw);
            self.displays = raw;
        }
    }

    fn effective_virtual_metrics(&self) -> (i32, i32, i32, i32) {
        let (vx, vy, vw, vh) = self.cached_virtual_metrics;
        if vw > 0 && vh > 0 {
            (vx, vy, vw, vh)
        } else {
            let (min_x, min_y, max_x, max_y) = self.cached_bounds;
            (
                min_x,
                min_y,
                (max_x - min_x + 1).max(1),
                (max_y - min_y + 1).max(1),
            )
        }
    }

    /// Move the cursor to exact virtual-desktop pixel `(ix, iy)` through
    /// `win32k`'s `CMouseProcessor` via `SendInput(MOUSEEVENTF_MOVE |
    /// MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)`.
    ///
    /// Unlike `SetCursorPos`, absolute `SendInput` avoids Windows pointer
    /// acceleration while still generating `WM_POINTERUPDATE` / `PointerMoved`
    /// events required by Windows 11 XAML Islands / WinUI (such as dragging
    /// system tray icons on the taskbar) and updating `GetLastInputInfo()`.
    fn send_absolute_move(&self, ix: i32, iy: i32) -> bool {
        let (dx, dy) = pixel_to_virtual_desktop_abs(ix, iy, self.effective_virtual_metrics());
        send_mouse_input(MOUSEINPUT {
            dx,
            dy,
            mouseData: 0,
            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            time: 0,
            dwExtraInfo: 0,
        })
    }

    pub fn displays(&mut self) -> Vec<DisplayRect> {
        self.refresh_displays();
        self.displays.clone()
    }

    pub fn sync_from_os_cursor(&mut self) {
        let mut pt = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&raw mut pt) } != 0 {
            self.cursor_x = f64::from(pt.x);
            self.cursor_y = f64::from(pt.y);
            self.last_committed = Some((pt.x, pt.y));
            self.last_motion_at = None;
        }
    }

    /// Wake a vanished (`SPI_GETMOUSEVANISH`) or suppressed (`CURSOR_SUPPRESSED`)
    /// Windows 11 cursor by sending a genuine NON-ZERO relative `SendInput`
    /// nudge through `CMouseProcessor` and immediately positioning at exact
    /// physical coordinates `(ix, iy)` via absolute virtual-desktop `SendInput`.
    ///
    /// Zero-delta `SendInput(MOUSEEVENTF_MOVE, 0, 0)` is treated as a no-op by
    /// Windows 11 when clearing `CURSOR_SUPPRESSED` / `gfMouseVanished`, and on
    /// touch-capable devices absolute moves alone may not clear
    /// `CURSOR_SUPPRESSED`, so a small non-zero relative displacement is used
    /// whenever visibility is uncertain.
    fn wake_cursor_with_nudge(
        &mut self,
        ix: i32,
        iy: i32,
        nudge_dx: i32,
        nudge_dy: i32,
        verify_strong: bool,
    ) -> bool {
        let (ndx, ndy) = if nudge_dx == 0 && nudge_dy == 0 {
            (1, 0)
        } else {
            (nudge_dx, nudge_dy)
        };
        let inp_ok = send_mouse_input(MOUSEINPUT {
            dx: ndx,
            dy: ndy,
            mouseData: 0,
            dwFlags: MOUSEEVENTF_MOVE,
            time: 0,
            dwExtraInfo: 0,
        });
        let mut pos_ok = self.send_absolute_move(ix, iy);

        if verify_strong && !is_cursor_fully_visible() {
            // Send two separate non-zero relative events (never in one batch, so
            // win32k cannot coalesce them to 0) to forcefully clear Windows 11
            // touch/no-mouse CURSOR_SUPPRESSED or app cursor hiding.
            let _ = send_mouse_input(MOUSEINPUT {
                dx: ndx.saturating_mul(2),
                dy: ndy.saturating_mul(2),
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            });
            let _ = send_mouse_input(MOUSEINPUT {
                dx: -ndx.saturating_mul(2),
                dy: -ndy.saturating_mul(2),
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            });
            pos_ok &= self.send_absolute_move(ix, iy);
        }

        let now = Instant::now();
        self.need_unvanish = false;
        self.last_visibility_check = now;
        self.cursor_wake_needed = !is_cursor_showing_flag();
        if pos_ok {
            self.last_committed = Some((ix, iy));
            self.last_motion_at = Some(now);
        }
        pos_ok && inp_ok
    }

    pub fn enter(&mut self, entry_edge: Edge, norm_pos_q16: u16) -> bool {
        self.refresh_displays();
        let (x, y) = norm_q16_to_position(&self.displays, entry_edge, None, norm_pos_q16);
        self.cursor_x = f64::from(x);
        self.cursor_y = f64::from(y);
        self.entry_guard = Some((entry_edge, Instant::now()));
        let _ = self.send_absolute_move(x, y);
        let (in_dx, in_dy) = match entry_edge {
            Edge::Top => (0, 1),
            Edge::Bottom => (0, -1),
            Edge::Left => (1, 0),
            Edge::Right => (-1, 0),
        };
        self.wake_cursor_with_nudge(x, y, in_dx, in_dy, true)
    }

    pub fn leave(&mut self) {
        self.entry_guard = None;
        self.last_committed = None;
        self.last_motion_at = None;
        self.release_all();
    }

    /// Returns crossed exit edges (up to two on diagonal corners) plus whether
    /// OS cursor positioning succeeded.
    ///
    /// Incoming `(dx_fp16, dy_fp16)` are in logical Hub pixels (already
    /// accelerated by the Hub OS). We apply a balanced HiDPI scale
    /// (`sqrt(scale_pct / 100.0)`), inject via absolute virtual-desktop
    /// `SendInput` for zero Windows double acceleration plus full
    /// `WM_POINTERUPDATE` / XAML taskbar drag compatibility, and run a
    /// closed-loop `GetCursorInfo` visibility guard that injects non-zero
    /// relative `SendInput` nudges whenever Windows suppresses or vanishes the
    /// cursor.
    pub fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> MotionResult {
        if query_virtual_screen_metrics() != self.cached_virtual_metrics {
            self.refresh_displays();
        }
        if let Some((lx, ly)) = self.last_committed
            && self
                .last_motion_at
                .is_none_or(|t| t.elapsed() >= OS_CURSOR_SYNC_IDLE)
        {
            let mut pt = POINT { x: 0, y: 0 };
            if unsafe { GetCursorPos(&raw mut pt) } != 0
                && ((pt.x - lx).abs() > 4 || (pt.y - ly).abs() > 4)
            {
                self.cursor_x = f64::from(pt.x);
                self.cursor_y = f64::from(pt.y);
                self.last_committed = Some((pt.x, pt.y));
            }
        }

        let scale = motion_scale_at(&self.displays, self.cursor_x, self.cursor_y);
        let dx = fp16_to_f64(dx_fp16) * scale;
        let dy = fp16_to_f64(dy_fp16) * scale;
        let nx = self.cursor_x + dx;
        let ny = self.cursor_y + dy;
        let bounds = self.cached_bounds;
        let (min_x, min_y, max_x, max_y) = bounds;

        let suppress = self
            .entry_guard
            .filter(|(_, at)| at.elapsed() < ENTRY_EDGE_GRACE)
            .map(|(edge, _)| edge);
        if suppress.is_none() {
            self.entry_guard = None;
        }
        let dragging = !self.pressed_buttons.is_empty();
        let (exits, exit_count) = if dragging {
            ([None, None], 0)
        } else {
            detect_exit_edges(nx, ny, bounds, suppress)
        };

        let clamped_x = nx.clamp(f64::from(min_x), f64::from(max_x));
        let clamped_y = ny.clamp(f64::from(min_y), f64::from(max_y));
        let (clamped_x, clamped_y) = clamp_to_displays(&self.displays, clamped_x, clamped_y);
        let prev_ix = self.cursor_x.round() as i32;
        let prev_iy = self.cursor_y.round() as i32;
        self.cursor_x = clamped_x;
        self.cursor_y = clamped_y;

        let new_ix = clamped_x.round() as i32;
        let new_iy = clamped_y.round() as i32;
        let mut ok = true;
        if new_ix != prev_ix || new_iy != prev_iy {
            let need_wake = self.need_unvanish
                || self.cursor_wake_needed
                || (self.last_visibility_check.elapsed() >= CURSOR_VISIBILITY_CHECK_INTERVAL && {
                    self.last_visibility_check = Instant::now();
                    if dragging {
                        !is_cursor_showing_flag()
                    } else {
                        !is_cursor_fully_visible()
                    }
                });
            if need_wake {
                let ndx = (new_ix - prev_ix).clamp(-3, 3);
                let ndy = (new_iy - prev_iy).clamp(-3, 3);
                ok = self.wake_cursor_with_nudge(new_ix, new_iy, ndx, ndy, false);
            } else {
                ok = self.send_absolute_move(new_ix, new_iy);
                if ok {
                    self.last_committed = Some((new_ix, new_iy));
                    self.last_motion_at = Some(Instant::now());
                }
            }
        }

        let mut leaves: [Option<(Edge, u16)>; 2] = [None, None];
        for (idx, edge) in exits.into_iter().take(exit_count).enumerate() {
            if let Some(edge) = edge {
                let norm = position_to_norm_q16(&self.displays, edge, None, new_ix, new_iy);
                leaves[idx] = Some((edge, norm));
            }
        }
        MotionResult {
            leaves,
            leaf_count: exit_count,
            cursor_ok: ok,
        }
    }

    pub fn replay_cursor(&mut self) -> bool {
        self.refresh_displays();
        let ix = self.cursor_x.round() as i32;
        let iy = self.cursor_y.round() as i32;
        let _ = self.send_absolute_move(ix, iy);
        self.wake_cursor_with_nudge(ix, iy, 1, 0, true)
    }

    pub fn button(&mut self, button: MouseButton, pressed: bool) -> bool {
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
        })
    }

    pub fn scroll(&self, dx_v120: i32, dy_v120: i32) -> bool {
        let mut ok = true;
        if dy_v120 != 0 {
            ok &= send_mouse_input(MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: dy_v120 as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            });
        }
        if dx_v120 != 0 {
            ok &= send_mouse_input(MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: dx_v120 as u32,
                dwFlags: MOUSEEVENTF_HWHEEL,
                time: 0,
                dwExtraInfo: 0,
            });
        }
        ok
    }

    pub fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> bool {
        if pressed {
            self.pressed_keys.insert((usage_page, usage));
            self.need_unvanish = true;
        } else {
            self.pressed_keys.remove(&(usage_page, usage));
        }
        if let Some(vk) = hid_to_win32_vk_override(usage_page, usage) {
            let flags = if pressed { 0 } else { KEYEVENTF_KEYUP };
            send_key_input(KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            })
        } else if let Some((scan, extended)) = hid_to_win32_scancode(usage_page, usage) {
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
            })
        } else if let Some(vk) = hid_to_win32_consumer_vk(usage_page, usage) {
            let flags = if pressed { 0 } else { KEYEVENTF_KEYUP };
            send_key_input(KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            })
        } else {
            true
        }
    }

    pub fn release_all(&mut self) {
        let keys: Vec<(u8, u16)> = self.pressed_keys.drain().collect();
        for (page, usage) in keys {
            let _ = self.key(page, usage, false);
        }
        let buttons: Vec<MouseButton> = self.pressed_buttons.drain().collect();
        for btn in buttons {
            let _ = self.button(btn, false);
        }
    }

    pub fn wake_display(&self) {
        unsafe {
            SetThreadExecutionState(ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        }
        let _ = send_mouse_input(MOUSEINPUT {
            dx: 1,
            dy: 0,
            mouseData: 0,
            dwFlags: MOUSEEVENTF_MOVE,
            time: 0,
            dwExtraInfo: 0,
        });
        let _ = send_mouse_input(MOUSEINPUT {
            dx: -1,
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

fn send_mouse_input(mi: MOUSEINPUT) -> bool {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi },
    };
    unsafe { SendInput(1, &raw const input, size_of::<INPUT>() as i32) > 0 }
}

fn send_key_input(ki: KEYBDINPUT) -> bool {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    };
    unsafe { SendInput(1, &raw const input, size_of::<INPUT>() as i32) > 0 }
}

// ---------------------------------------------------------------------------
// Full-Duplex Binary Streaming Pipe Client (Zero Round-Trip Wait on Hot Path)

struct ElevatedPipeClient {
    cmd_writer: File,
    alive: Arc<AtomicBool>,
    _evt_thread: thread::JoinHandle<()>,
}

impl ElevatedPipeClient {
    fn connect(events: Arc<Mutex<Option<Sender<EmulateEvent>>>>) -> Result<Self, String> {
        let mut cmd_writer = OpenOptions::new()
            .write(true)
            .open(WINDOWS_KVM_CMD_PIPE)
            .map_err(|e| format!("open elevated KVM cmd pipe: {e}"))?;
        let evt_file = OpenOptions::new()
            .read(true)
            .open(WINDOWS_KVM_EVT_PIPE)
            .map_err(|e| format!("open elevated KVM evt pipe: {e}"))?;
        let mut evt_reader = BufReader::with_capacity(512, evt_file);

        let mut buf = [0u8; 16];
        let n = encode_cmd_into(&ElevatedCmd::Ping, &mut buf);
        cmd_writer
            .write_all(&buf[..n])
            .map_err(|e| format!("write elevated ping: {e}"))?;

        match read_evt(&mut evt_reader).map_err(|e| format!("read elevated pong: {e}"))? {
            ElevatedEvt::Pong { elevated: true, .. } => {}
            _ => return Err("elevated KVM service did not confirm elevation".into()),
        }

        let alive = Arc::new(AtomicBool::new(true));
        let alive_rx = alive.clone();
        let evt_thread = thread::Builder::new()
            .name("kvm-win32-elevated-evt".into())
            .spawn(move || {
                boost_current_thread_priority();
                while let Ok(evt) = read_evt(&mut evt_reader) {
                    if let ElevatedEvt::LeaveRequested {
                        exit_edge,
                        norm_pos_q16,
                    } = evt
                        && let Some(tx) = events.lock().unwrap().as_ref()
                    {
                        let _ = tx.send(EmulateEvent::LeaveRequested {
                            exit_edge,
                            norm_pos_q16,
                        });
                    }
                }
                alive_rx.store(false, Ordering::Release);
            })
            .map_err(|e| format!("spawn elevated event thread: {e}"))?;

        Ok(Self {
            cmd_writer,
            alive,
            _evt_thread: evt_thread,
        })
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Fire-and-forget binary write (1..=9 bytes, zero heap alloc, zero round-trip wait).
    fn send(&mut self, cmd: &ElevatedCmd) -> Result<(), String> {
        if !self.is_alive() {
            return Err("elevated event pipe closed".into());
        }
        let mut buf = [0u8; 16];
        let n = encode_cmd_into(cmd, &mut buf);
        self.cmd_writer
            .write_all(&buf[..n])
            .map_err(|e| format!("write elevated pipe: {e}"))
    }
}

// ---------------------------------------------------------------------------
// Windows Emulate Backend (Client)

pub struct WindowsEmulateBackend {
    prefer_elevated: bool,
    pipe: Option<ElevatedPipeClient>,
    last_pipe_attempt: Option<Instant>,
    local: Win32Injector,
    events: Arc<Mutex<Option<Sender<EmulateEvent>>>>,
}

impl WindowsEmulateBackend {
    pub fn new(prefer_elevated: bool) -> Result<Self, String> {
        let events = Arc::new(Mutex::new(None));
        let pipe = if prefer_elevated {
            ElevatedPipeClient::connect(events.clone()).ok()
        } else {
            None
        };
        Ok(Self {
            prefer_elevated,
            pipe,
            last_pipe_attempt: prefer_elevated.then(Instant::now),
            local: Win32Injector::new(),
            events,
        })
    }

    fn ensure_elevated_pipe(&mut self, force: bool) {
        if self.pipe.as_ref().is_some_and(|p| !p.is_alive()) {
            self.pipe = None;
        }
        if self.prefer_elevated
            && self.pipe.is_none()
            && (force
                || self
                    .last_pipe_attempt
                    .is_none_or(|at| at.elapsed() >= ELEVATED_RECONNECT_INTERVAL))
        {
            self.last_pipe_attempt = Some(Instant::now());
            if let Ok(pipe) = ElevatedPipeClient::connect(self.events.clone()) {
                self.pipe = Some(pipe);
            }
        }
    }

    fn send_elevated(&mut self, cmd: ElevatedCmd) -> bool {
        if self.pipe.as_ref().is_some_and(|p| !p.is_alive()) {
            self.pipe = None;
        }
        if let Some(pipe) = self.pipe.as_mut() {
            if pipe.send(&cmd).is_ok() {
                return true;
            }
            self.pipe = None;
        }
        false
    }
}

impl EmulateBackend for WindowsEmulateBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let elevated = self.pipe.as_ref().is_some_and(ElevatedPipeClient::is_alive);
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
        *self.events.lock().unwrap() = Some(events);
        Ok(())
    }

    fn enter(&mut self, entry_edge: Edge, norm_pos_q16: u16, lock_state: u8) -> Result<(), String> {
        self.ensure_elevated_pipe(true);
        if self.send_elevated(ElevatedCmd::Enter {
            entry_edge,
            norm_pos_q16,
            lock_state,
        }) {
            return Ok(());
        }
        let _ = self.local.enter(entry_edge, norm_pos_q16);
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        if self.send_elevated(ElevatedCmd::Leave) {
            return Ok(());
        }
        self.local.leave();
        Ok(())
    }

    fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Result<(), String> {
        if self.pipe.is_none() {
            self.ensure_elevated_pipe(false);
        }
        if self.send_elevated(ElevatedCmd::MotionRel { dx_fp16, dy_fp16 }) {
            return Ok(());
        }
        if self.local.last_committed.is_none() {
            self.local.sync_from_os_cursor();
        }
        let res = self.local.motion_rel(dx_fp16, dy_fp16);
        if res.leaf_count > 0
            && let Some(tx) = self.events.lock().unwrap().as_ref()
        {
            for (exit_edge, norm_pos_q16) in res.leaves.into_iter().take(res.leaf_count).flatten() {
                let _ = tx.send(EmulateEvent::LeaveRequested {
                    exit_edge,
                    norm_pos_q16,
                });
            }
        }
        Ok(())
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String> {
        if self.send_elevated(ElevatedCmd::Button {
            button: button as u8,
            pressed,
        }) {
            return Ok(());
        }
        let _ = self.local.button(button, pressed);
        Ok(())
    }

    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String> {
        if self.send_elevated(ElevatedCmd::Scroll { dx_v120, dy_v120 }) {
            return Ok(());
        }
        let _ = self.local.scroll(dx_v120, dy_v120);
        Ok(())
    }

    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String> {
        if self.send_elevated(ElevatedCmd::Key {
            usage_page,
            usage,
            pressed,
        }) {
            return Ok(());
        }
        let _ = self.local.key(usage_page, usage, pressed);
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), String> {
        if self.send_elevated(ElevatedCmd::ReleaseAll) {
            return Ok(());
        }
        self.local.release_all();
        Ok(())
    }

    fn wake_display(&mut self) {
        if !self.send_elevated(ElevatedCmd::WakeDisplay) {
            self.local.wake_display();
        }
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        if !self.send_elevated(ElevatedCmd::SetPreventSleep { active }) {
            self.local.set_prevent_sleep(active);
        }
    }

    fn needs_client_key_repeat(&self) -> bool {
        true
    }

    fn key_repeat_params(&self) -> (Duration, Duration) {
        query_windows_key_repeat()
    }

    fn stop(&mut self) {
        let _ = self.release_all();
        self.set_prevent_sleep(false);
        self.pipe = None;
        *self.events.lock().unwrap() = None;
    }
}

// ---------------------------------------------------------------------------
// Windows Capture Backend (Hub) via Low-Level Mouse & Keyboard Hooks

struct HookShared {
    displays: Mutex<Vec<DisplayRect>>,
    barriers: Mutex<Vec<EdgeSegment>>,
    events: Mutex<Option<Sender<CaptureEvent>>>,
    captured: AtomicBool,
    next_capture_id: AtomicU64,
    active_capture_id: AtomicU64,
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
            next_capture_id: AtomicU64::new(1),
            active_capture_id: AtomicU64::new(0),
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
                            let scale = {
                                let displays = state.displays.lock().unwrap();
                                motion_scale_at(&displays, f64::from(center.0), f64::from(center.1))
                            };
                            let _ = tx.send(CaptureEvent::PointerMotionRel {
                                dx_fp16: f64_to_fp16(f64::from(dx) / scale),
                                dy_fp16: f64_to_fp16(f64::from(dy) / scale),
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
            // Do not hijack the cursor into a neighbor screen while the user is
            // dragging a window, scrollbar, selection, or taskbar icon near the edge.
            let dragging = unsafe {
                GetAsyncKeyState(i32::from(VK_LBUTTON)) < 0
                    || GetAsyncKeyState(i32::from(VK_RBUTTON)) < 0
                    || GetAsyncKeyState(i32::from(VK_MBUTTON)) < 0
            };
            if dragging {
                return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
            }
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
                let cid = state.next_capture_id.fetch_add(1, Ordering::AcqRel).max(1);
                state.active_capture_id.store(cid, Ordering::Release);
                state.captured.store(true, Ordering::Release);
                unsafe {
                    SetCursorPos(center.0, center.1);
                }
                if let Some(tx) = state.events.lock().unwrap().as_ref() {
                    let _ = tx.send(CaptureEvent::EdgeCrossed {
                        capture_id: cid,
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
                    // Windows WH_KEYBOARD_LL sets LLKHF_EXTENDED on Right Shift (0x36)
                    // even though Set 1 RShift is non-extended, and Pause arrives as VK_PAUSE.
                    let hid = if info.vkCode == u32::from(VK_PAUSE) {
                        Some((USAGE_PAGE_KEYBOARD, HID_KEY_PAUSE))
                    } else {
                        let extended = if info.scanCode == 0x36 {
                            false
                        } else {
                            (info.flags & LLKHF_EXTENDED) != 0
                        };
                        win32_scancode_to_hid(info.scanCode as u16, extended)
                            .or_else(|| win32_vk_to_consumer_hid(info.vkCode as u16))
                    };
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
                boost_current_thread_priority();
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
        let state = hook_state();
        *state.center.lock().unwrap() = center;
        let cid = state.next_capture_id.fetch_add(1, Ordering::AcqRel).max(1);
        state.active_capture_id.store(cid, Ordering::Release);
        state.captured.store(true, Ordering::Release);
        unsafe {
            SetCursorPos(center.0, center.1);
        }
        Ok(())
    }

    fn release_capture(
        &mut self,
        warp_x: i32,
        warp_y: i32,
        capture_id: Option<u64>,
    ) -> Result<(), String> {
        let state = hook_state();
        if let Some(expected) = capture_id {
            let cur = state.active_capture_id.load(Ordering::Acquire);
            if cur != 0 && cur != expected {
                return Ok(());
            }
        }
        state.captured.store(false, Ordering::Release);
        state.active_capture_id.store(0, Ordering::Release);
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
