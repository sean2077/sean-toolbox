//! macOS KVM backend built on Quartz CoreGraphics (`CGEventTap` / `CGEventPost`),
//! Accessibility / Input Monitoring permission checks, and IOKit sleep assertion.

use crate::backend::{
    CaptureBackend, CaptureEvent, EmulateBackend, EmulateEvent, PlatformCapabilities,
};
use crate::hid::{
    HID_KEY_LEFT_ALT, HID_KEY_LEFT_CTRL, HID_KEY_LEFT_SHIFT, HID_KEY_LEFT_SUPER,
    USAGE_PAGE_KEYBOARD, hid_to_macos_keycode, macos_keycode_to_hid,
};
use crate::protocol::{DisplayRect, Edge, MouseButton, f64_to_fp16, fp16_to_f64};
use crate::topology::{
    EdgeSegment, clamp_to_displays, detect_exit_edges, norm_q16_to_position, position_to_norm_q16,
    primary_display_center,
};
use core_foundation::{
    base::TCFType,
    mach_port::{CFMachPort, CFMachPortInvalidate, CFMachPortRef},
    runloop::{CFRunLoop, kCFRunLoopCommonModes},
    string::CFString,
};
use core_graphics::{
    display::{CGDirectDisplayID, CGDisplay, CGPoint},
    event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField},
    event_source::{CGEventSource, CGEventSourceStateID},
};
use std::{
    collections::HashSet,
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread,
    time::{Duration, Instant},
};

const ENTRY_EDGE_GRACE: Duration = Duration::from_millis(120);

type CGEventTapCallback = unsafe extern "C" fn(
    proxy: *const c_void,
    kind: u32,
    event: *mut c_void,
    user_info: *mut c_void,
) -> *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGAssociateMouseAndMouseCursorPosition(connected: bool) -> i32;
    fn CGWarpMouseCursorPosition(new_cursor_position: CGPoint) -> i32;
    fn CGDisplayHideCursor(display: CGDirectDisplayID) -> i32;
    fn CGDisplayShowCursor(display: CGDirectDisplayID) -> i32;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallback,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *const c_void) -> u64;
    fn CGEventCreateScrollWheelEvent2(
        source: *const c_void,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> *mut c_void;
    fn CGEventPost(tap: u32, event: *const c_void);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: *const c_void,
        level: u32,
        reason: *const c_void,
        assertion_id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion_id: u32) -> i32;
}

const K_CG_SCROLL_EVENT_UNIT_PIXEL: u32 = 0;
const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;

const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: u32 = 7;
const K_CG_EVENT_KEY_DOWN: u32 = 10;
const K_CG_EVENT_KEY_UP: u32 = 11;
const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
const K_CG_EVENT_SCROLL_WHEEL: u32 = 22;
const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;
const K_CG_EVENT_OTHER_MOUSE_DRAGGED: u32 = 27;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

fn check_macos_permissions() -> (bool, Option<String>) {
    let ax = unsafe { AXIsProcessTrusted() };
    let listen = unsafe { CGPreflightListenEventAccess() };
    if ax && listen {
        (true, None)
    } else {
        let mut missing = Vec::new();
        if !ax {
            missing.push("辅助功能（Accessibility）");
        }
        if !listen {
            missing.push("输入监控（Input Monitoring）");
        }
        (
            false,
            Some(format!(
                "请在「系统设置 → 隐私与安全性」中为 Sean Toolbox 开启：{}",
                missing.join("、")
            )),
        )
    }
}

pub fn query_macos_displays() -> Vec<DisplayRect> {
    let mut displays = Vec::new();
    if let Ok(ids) = CGDisplay::active_displays() {
        for id in ids {
            let d = CGDisplay::new(id);
            let bounds = d.bounds();
            displays.push(DisplayRect {
                name: format!("Display-{id}"),
                x: bounds.origin.x.round() as i32,
                y: bounds.origin.y.round() as i32,
                width: bounds.size.width.round().max(1.0) as u32,
                height: bounds.size.height.round().max(1.0) as u32,
                scale_pct: 100,
                primary: d.is_main(),
            });
        }
    }
    if displays.is_empty() {
        displays.push(DisplayRect {
            name: "Main".into(),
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

struct SleepAssertion {
    id: Option<u32>,
}

impl SleepAssertion {
    fn new() -> Self {
        Self { id: None }
    }

    fn set_active(&mut self, active: bool) {
        if active && self.id.is_none() {
            let kind = CFString::new("PreventUserIdleDisplaySleep");
            let reason = CFString::new("Sean Toolbox Cross-machine KVM active");
            let mut aid: u32 = 0;
            let rc = unsafe {
                IOPMAssertionCreateWithName(
                    kind.as_concrete_TypeRef().cast(),
                    K_IOPM_ASSERTION_LEVEL_ON,
                    reason.as_concrete_TypeRef().cast(),
                    &raw mut aid,
                )
            };
            if rc == 0 {
                self.id = Some(aid);
            }
        } else if !active && let Some(aid) = self.id.take() {
            unsafe {
                IOPMAssertionRelease(aid);
            }
        }
    }
}

impl Drop for SleepAssertion {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

// ---------------------------------------------------------------------------
// macOS Capture Backend (Hub)

struct MacCaptureState {
    displays: Vec<DisplayRect>,
    barriers: Vec<EdgeSegment>,
    captured: bool,
    next_capture_id: u64,
    active_capture_id: Option<u64>,
    last_flags: CGEventFlags,
}

pub struct MacosCaptureBackend {
    state: Arc<Mutex<MacCaptureState>>,
    runloop: Arc<Mutex<Option<CFRunLoop>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    sleep: SleepAssertion,
}

impl MacosCaptureBackend {
    pub fn new() -> Result<Self, String> {
        let displays = query_macos_displays();
        Ok(Self {
            state: Arc::new(Mutex::new(MacCaptureState {
                displays,
                barriers: Vec::new(),
                captured: false,
                next_capture_id: 1,
                active_capture_id: None,
                last_flags: CGEventFlags::empty(),
            })),
            runloop: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            sleep: SleepAssertion::new(),
        })
    }
}

impl CaptureBackend for MacosCaptureBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let (ok, hint) = check_macos_permissions();
        PlatformCapabilities {
            backend_name: "macos-quartz".into(),
            elevated_service: false,
            permission_ok: ok,
            permission_hint: hint,
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        let displays = query_macos_displays();
        self.state.lock().unwrap().displays = displays.clone();
        displays
    }

    fn start(&mut self, events: Sender<CaptureEvent>) -> Result<(), String> {
        let state = self.state.clone();
        let runloop_slot = self.runloop.clone();
        let stop = self.stop.clone();

        let handle = thread::Builder::new()
            .name("kvm-macos-capture".into())
            .spawn(move || {
                let mask: u64 = [
                    K_CG_EVENT_LEFT_MOUSE_DOWN,
                    K_CG_EVENT_LEFT_MOUSE_UP,
                    K_CG_EVENT_RIGHT_MOUSE_DOWN,
                    K_CG_EVENT_RIGHT_MOUSE_UP,
                    K_CG_EVENT_MOUSE_MOVED,
                    K_CG_EVENT_LEFT_MOUSE_DRAGGED,
                    K_CG_EVENT_RIGHT_MOUSE_DRAGGED,
                    K_CG_EVENT_KEY_DOWN,
                    K_CG_EVENT_KEY_UP,
                    K_CG_EVENT_FLAGS_CHANGED,
                    K_CG_EVENT_SCROLL_WHEEL,
                    K_CG_EVENT_OTHER_MOUSE_DOWN,
                    K_CG_EVENT_OTHER_MOUSE_UP,
                    K_CG_EVENT_OTHER_MOUSE_DRAGGED,
                ]
                .into_iter()
                .fold(0u64, |acc, kind| acc | (1u64 << kind));

                let ctx_ptr = Box::into_raw(Box::new(MacTapContext {
                    state,
                    events: events.clone(),
                    mach_port: std::ptr::null_mut(),
                }));
                let tap_ref = unsafe {
                    CGEventTapCreate(
                        K_CG_SESSION_EVENT_TAP,
                        K_CG_HEAD_INSERT_EVENT_TAP,
                        K_CG_EVENT_TAP_OPTION_DEFAULT,
                        mask,
                        mac_tap_callback,
                        ctx_ptr.cast(),
                    )
                };
                if tap_ref.is_null() {
                    unsafe {
                        drop(Box::from_raw(ctx_ptr));
                    }
                    let _ = events.send(CaptureEvent::BackendError(
                        "无法创建 macOS CGEventTap，请授予辅助功能与输入监控权限".into(),
                    ));
                    return;
                }
                unsafe {
                    (*ctx_ptr).mach_port = tap_ref;
                }
                let mach_port = unsafe { CFMachPort::wrap_under_create_rule(tap_ref) };
                let Ok(loop_source) = mach_port.create_runloop_source(0) else {
                    unsafe {
                        CFMachPortInvalidate(tap_ref);
                        drop(mach_port);
                        drop(Box::from_raw(ctx_ptr));
                    }
                    return;
                };
                let current = CFRunLoop::get_current();
                unsafe {
                    current.add_source(&loop_source, kCFRunLoopCommonModes);
                    CGEventTapEnable(tap_ref, true);
                }
                *runloop_slot.lock().unwrap() = Some(current.clone());
                if !stop.load(Ordering::Acquire) {
                    CFRunLoop::run_current();
                }
                *runloop_slot.lock().unwrap() = None;
                unsafe {
                    CGEventTapEnable(tap_ref, false);
                    CFMachPortInvalidate(tap_ref);
                    current.remove_source(&loop_source, kCFRunLoopCommonModes);
                }
                drop(mach_port);
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
            })
            .map_err(|e| format!("spawn macOS capture thread: {e}"))?;
        self.thread = Some(handle);
        Ok(())
    }

    fn set_barriers(&mut self, barriers: Vec<EdgeSegment>) -> Result<(), String> {
        self.state.lock().unwrap().barriers = barriers;
        Ok(())
    }

    fn begin_capture(&mut self) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        let cid = s.next_capture_id;
        s.next_capture_id = s.next_capture_id.wrapping_add(1).max(1);
        s.active_capture_id = Some(cid);
        s.captured = true;
        unsafe {
            CGAssociateMouseAndMouseCursorPosition(false);
            CGDisplayHideCursor(CGDisplay::main().id);
        }
        Ok(())
    }

    fn release_capture(
        &mut self,
        warp_x: i32,
        warp_y: i32,
        capture_id: Option<u64>,
    ) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        if let Some(expected) = capture_id
            && s.active_capture_id != Some(expected)
        {
            return Ok(());
        }
        s.captured = false;
        s.active_capture_id = None;
        unsafe {
            CGWarpMouseCursorPosition(CGPoint::new(f64::from(warp_x), f64::from(warp_y)));
            CGAssociateMouseAndMouseCursorPosition(true);
            CGDisplayShowCursor(CGDisplay::main().id);
        }
        Ok(())
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.sleep.set_active(active);
    }

    fn needs_client_key_repeat(&self) -> bool {
        true
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        {
            let mut s = self.state.lock().unwrap();
            if s.captured {
                s.captured = false;
                unsafe {
                    CGAssociateMouseAndMouseCursorPosition(true);
                    CGDisplayShowCursor(CGDisplay::main().id);
                }
            }
        }
        if let Some(rl) = self.runloop.lock().unwrap().take() {
            rl.stop();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.sleep.set_active(false);
    }
}

struct MacTapContext {
    state: Arc<Mutex<MacCaptureState>>,
    events: Sender<CaptureEvent>,
    mach_port: CFMachPortRef,
}

unsafe extern "C" fn mac_tap_callback(
    _proxy: *const c_void,
    kind: u32,
    event: *mut c_void,
    user_info: *mut c_void,
) -> *mut c_void {
    if user_info.is_null() {
        return event;
    }
    let ctx = unsafe { &*user_info.cast::<MacTapContext>() };
    if kind == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT || kind == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT {
        if !ctx.mach_port.is_null() {
            unsafe {
                CGEventTapEnable(ctx.mach_port, true);
            }
        }
        return event;
    }
    if event.is_null() {
        return event;
    }
    if handle_mac_tap_event(&ctx.state, &ctx.events, kind, event) {
        std::ptr::null_mut()
    } else {
        event
    }
}

fn handle_mac_tap_event(
    state: &Arc<Mutex<MacCaptureState>>,
    events: &Sender<CaptureEvent>,
    kind: u32,
    event: *const c_void,
) -> bool {
    let mut s = state.lock().unwrap();
    if s.captured {
        match kind {
            K_CG_EVENT_MOUSE_MOVED
            | K_CG_EVENT_LEFT_MOUSE_DRAGGED
            | K_CG_EVENT_RIGHT_MOUSE_DRAGGED
            | K_CG_EVENT_OTHER_MOUSE_DRAGGED => {
                let dx =
                    unsafe { CGEventGetIntegerValueField(event, EventField::MOUSE_EVENT_DELTA_X) };
                let dy =
                    unsafe { CGEventGetIntegerValueField(event, EventField::MOUSE_EVENT_DELTA_Y) };
                if dx != 0 || dy != 0 {
                    let _ = events.send(CaptureEvent::PointerMotionRel {
                        dx_fp16: f64_to_fp16(dx as f64),
                        dy_fp16: f64_to_fp16(dy as f64),
                    });
                }
            }
            K_CG_EVENT_LEFT_MOUSE_DOWN | K_CG_EVENT_LEFT_MOUSE_UP => {
                let _ = events.send(CaptureEvent::PointerButton {
                    button: MouseButton::Left,
                    pressed: kind == K_CG_EVENT_LEFT_MOUSE_DOWN,
                });
            }
            K_CG_EVENT_RIGHT_MOUSE_DOWN | K_CG_EVENT_RIGHT_MOUSE_UP => {
                let _ = events.send(CaptureEvent::PointerButton {
                    button: MouseButton::Right,
                    pressed: kind == K_CG_EVENT_RIGHT_MOUSE_DOWN,
                });
            }
            K_CG_EVENT_OTHER_MOUSE_DOWN | K_CG_EVENT_OTHER_MOUSE_UP => {
                let num = unsafe {
                    CGEventGetIntegerValueField(event, EventField::MOUSE_EVENT_BUTTON_NUMBER)
                };
                let btn = match num {
                    2 => Some(MouseButton::Middle),
                    3 => Some(MouseButton::Back),
                    4 => Some(MouseButton::Forward),
                    _ => None,
                };
                if let Some(button) = btn {
                    let _ = events.send(CaptureEvent::PointerButton {
                        button,
                        pressed: kind == K_CG_EVENT_OTHER_MOUSE_DOWN,
                    });
                }
            }
            K_CG_EVENT_SCROLL_WHEEL => {
                let dy = unsafe {
                    CGEventGetIntegerValueField(event, EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1)
                };
                let dx = unsafe {
                    CGEventGetIntegerValueField(event, EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2)
                };
                if dx != 0 || dy != 0 {
                    // macOS axis 2 positive = scroll left; normalize to protocol
                    // convention (positive dx_v120 = scroll right, positive dy_v120 = up).
                    let _ = events.send(CaptureEvent::PointerScroll {
                        dx_v120: -(dx as i32) * 120,
                        dy_v120: (dy as i32) * 120,
                    });
                }
            }
            K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP => {
                let keycode = unsafe {
                    CGEventGetIntegerValueField(event, EventField::KEYBOARD_EVENT_KEYCODE)
                } as u16;
                if let Some((page, usage)) = macos_keycode_to_hid(keycode) {
                    let _ = events.send(CaptureEvent::KeyEvent {
                        usage_page: page,
                        usage,
                        pressed: kind == K_CG_EVENT_KEY_DOWN,
                    });
                }
            }
            K_CG_EVENT_FLAGS_CHANGED => {
                let flags = CGEventFlags::from_bits_truncate(unsafe { CGEventGetFlags(event) });
                let prev = s.last_flags;
                s.last_flags = flags;
                for (flag, usage) in [
                    (CGEventFlags::CGEventFlagControl, HID_KEY_LEFT_CTRL),
                    (CGEventFlags::CGEventFlagShift, HID_KEY_LEFT_SHIFT),
                    (CGEventFlags::CGEventFlagAlternate, HID_KEY_LEFT_ALT),
                    (CGEventFlags::CGEventFlagCommand, HID_KEY_LEFT_SUPER),
                ] {
                    let was = prev.contains(flag);
                    let now = flags.contains(flag);
                    if was != now {
                        let _ = events.send(CaptureEvent::KeyEvent {
                            usage_page: USAGE_PAGE_KEYBOARD,
                            usage,
                            pressed: now,
                        });
                    }
                }
            }
            _ => {}
        }
        return true;
    }

    if kind == K_CG_EVENT_MOUSE_MOVED && !s.barriers.is_empty() {
        let loc = unsafe { CGEventGetLocation(event) };
        let px = loc.x.round() as i32;
        let py = loc.y.round() as i32;
        let hit = s
            .barriers
            .iter()
            .find(|seg| match seg.edge {
                Edge::Left => px <= seg.x1 && py >= seg.y1 && py <= seg.y2,
                Edge::Right => px >= seg.x1 - 1 && py >= seg.y1 && py <= seg.y2,
                Edge::Top => py <= seg.y1 && px >= seg.x1 && px <= seg.x2,
                Edge::Bottom => py >= seg.y1 - 1 && px >= seg.x1 && px <= seg.x2,
            })
            .copied();
        if let Some(seg) = hit {
            let norm = position_to_norm_q16(&s.displays, seg.edge, None, px, py);
            let cid = s.next_capture_id;
            s.next_capture_id = s.next_capture_id.wrapping_add(1).max(1);
            s.active_capture_id = Some(cid);
            s.captured = true;
            unsafe {
                CGAssociateMouseAndMouseCursorPosition(false);
                CGDisplayHideCursor(CGDisplay::main().id);
            }
            let _ = events.send(CaptureEvent::EdgeCrossed {
                capture_id: cid,
                edge: seg.edge,
                norm_pos_q16: norm,
                lock_state: 0,
            });
            return true;
        }
    }

    false
}

// ---------------------------------------------------------------------------
// macOS Emulate Backend (Client)

pub struct MacosEmulateBackend {
    displays: Vec<DisplayRect>,
    events: Option<Sender<EmulateEvent>>,
    cursor_x: f64,
    cursor_y: f64,
    entry_guard: Option<(Edge, Instant)>,
    pressed_keys: HashSet<u16>,
    pressed_buttons: HashSet<MouseButton>,
    mod_flags: CGEventFlags,
    sleep: SleepAssertion,
}

impl MacosEmulateBackend {
    pub fn new() -> Result<Self, String> {
        let displays = query_macos_displays();
        let (cx, cy) = primary_display_center(&displays);
        Ok(Self {
            displays,
            events: None,
            cursor_x: f64::from(cx),
            cursor_y: f64::from(cy),
            entry_guard: None,
            pressed_keys: HashSet::new(),
            pressed_buttons: HashSet::new(),
            mod_flags: CGEventFlags::empty(),
            sleep: SleepAssertion::new(),
        })
    }

    fn bounds(&self) -> (i32, i32, i32, i32) {
        let min_x = self.displays.iter().map(|d| d.x).min().unwrap_or(0);
        let min_y = self.displays.iter().map(|d| d.y).min().unwrap_or(0);
        let max_x = self.displays.iter().map(|d| d.right()).max().unwrap_or(1) - 1;
        let max_y = self.displays.iter().map(|d| d.bottom()).max().unwrap_or(1) - 1;
        (min_x, min_y, max_x.max(min_x), max_y.max(min_y))
    }

    fn source() -> Result<CGEventSource, String> {
        CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|()| "failed to create macOS CGEventSource".into())
    }
}

impl EmulateBackend for MacosEmulateBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        let (ok, hint) = check_macos_permissions();
        PlatformCapabilities {
            backend_name: "macos-quartz".into(),
            elevated_service: false,
            permission_ok: ok,
            permission_hint: hint,
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        query_macos_displays()
    }

    fn start(&mut self, events: Sender<EmulateEvent>) -> Result<(), String> {
        self.events = Some(events);
        Ok(())
    }

    fn enter(
        &mut self,
        entry_edge: Edge,
        norm_pos_q16: u16,
        _lock_state: u8,
    ) -> Result<(), String> {
        self.displays = query_macos_displays();
        let (x, y) = norm_q16_to_position(&self.displays, entry_edge, None, norm_pos_q16);
        self.cursor_x = f64::from(x);
        self.cursor_y = f64::from(y);
        self.entry_guard = Some((entry_edge, Instant::now()));
        unsafe {
            CGWarpMouseCursorPosition(CGPoint::new(self.cursor_x, self.cursor_y));
        }
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        self.entry_guard = None;
        self.release_all()
    }

    fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Result<(), String> {
        let nx = self.cursor_x + fp16_to_f64(dx_fp16);
        let ny = self.cursor_y + fp16_to_f64(dy_fp16);
        let bounds = self.bounds();
        let (min_x, min_y, max_x, max_y) = bounds;
        let suppress = self
            .entry_guard
            .filter(|(_, at)| at.elapsed() < ENTRY_EDGE_GRACE)
            .map(|(edge, _)| edge);
        if suppress.is_none() {
            self.entry_guard = None;
        }
        let (exits, exit_count) = if !self.pressed_buttons.is_empty() {
            ([None, None], 0)
        } else {
            detect_exit_edges(nx, ny, bounds, suppress)
        };
        let (cx, cy) = clamp_to_displays(
            &self.displays,
            nx.clamp(f64::from(min_x), f64::from(max_x)),
            ny.clamp(f64::from(min_y), f64::from(max_y)),
        );
        self.cursor_x = cx;
        self.cursor_y = cy;

        if exit_count > 0
            && let Some(tx) = &self.events
        {
            for exit_edge in exits.into_iter().take(exit_count).flatten() {
                let norm = position_to_norm_q16(
                    &self.displays,
                    exit_edge,
                    None,
                    self.cursor_x.round() as i32,
                    self.cursor_y.round() as i32,
                );
                let _ = tx.send(EmulateEvent::LeaveRequested {
                    exit_edge,
                    norm_pos_q16: norm,
                });
            }
        }

        let src = Self::source()?;
        let pt = CGPoint::new(self.cursor_x, self.cursor_y);
        let (ev_type, btn, other_num) = if self.pressed_buttons.contains(&MouseButton::Left) {
            (CGEventType::LeftMouseDragged, CGMouseButton::Left, None)
        } else if self.pressed_buttons.contains(&MouseButton::Right) {
            (CGEventType::RightMouseDragged, CGMouseButton::Right, None)
        } else if self.pressed_buttons.contains(&MouseButton::Middle) {
            (
                CGEventType::OtherMouseDragged,
                CGMouseButton::Center,
                Some(2),
            )
        } else if self.pressed_buttons.contains(&MouseButton::Back) {
            (
                CGEventType::OtherMouseDragged,
                CGMouseButton::Center,
                Some(3),
            )
        } else if self.pressed_buttons.contains(&MouseButton::Forward) {
            (
                CGEventType::OtherMouseDragged,
                CGMouseButton::Center,
                Some(4),
            )
        } else {
            (CGEventType::MouseMoved, CGMouseButton::Left, None)
        };
        if let Ok(ev) = CGEvent::new_mouse_event(src, ev_type, pt, btn) {
            if let Some(num) = other_num {
                ev.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, num);
            }
            ev.set_flags(self.mod_flags);
            ev.post(CGEventTapLocation::HID);
        }
        Ok(())
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String> {
        if pressed {
            self.pressed_buttons.insert(button);
        } else {
            self.pressed_buttons.remove(&button);
        }
        let src = Self::source()?;
        let pt = CGPoint::new(self.cursor_x, self.cursor_y);
        let (ev_type, cg_btn, other_num) = match (button, pressed) {
            (MouseButton::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left, None),
            (MouseButton::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left, None),
            (MouseButton::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right, None),
            (MouseButton::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right, None),
            (MouseButton::Middle, true) => {
                (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(2))
            }
            (MouseButton::Middle, false) => {
                (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(2))
            }
            (MouseButton::Back, true) => {
                (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(3))
            }
            (MouseButton::Back, false) => {
                (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(3))
            }
            (MouseButton::Forward, true) => {
                (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(4))
            }
            (MouseButton::Forward, false) => {
                (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(4))
            }
        };
        if let Ok(ev) = CGEvent::new_mouse_event(src, ev_type, pt, cg_btn) {
            if let Some(num) = other_num {
                ev.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, num);
            }
            ev.set_flags(self.mod_flags);
            ev.post(CGEventTapLocation::HID);
        }
        Ok(())
    }

    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String> {
        let px_y = (dy_v120 as f64 / 4.0).round() as i32;
        let px_x = (-dx_v120 as f64 / 4.0).round() as i32;
        unsafe {
            let ev = CGEventCreateScrollWheelEvent2(
                std::ptr::null(),
                K_CG_SCROLL_EVENT_UNIT_PIXEL,
                2,
                px_y,
                px_x,
                0,
            );
            if !ev.is_null() {
                CGEventPost(K_CG_HID_EVENT_TAP, ev.cast());
                core_foundation::base::CFRelease(ev.cast());
            }
        }
        Ok(())
    }

    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String> {
        let Some(keycode) = hid_to_macos_keycode(usage_page, usage) else {
            return Ok(());
        };
        if pressed {
            self.pressed_keys.insert(keycode);
        } else {
            self.pressed_keys.remove(&keycode);
        }
        let flag = match (usage_page, usage) {
            (USAGE_PAGE_KEYBOARD, 0xE0 | 0xE4) => Some(CGEventFlags::CGEventFlagControl),
            (USAGE_PAGE_KEYBOARD, 0xE1 | 0xE5) => Some(CGEventFlags::CGEventFlagShift),
            (USAGE_PAGE_KEYBOARD, 0xE2 | 0xE6) => Some(CGEventFlags::CGEventFlagAlternate),
            (USAGE_PAGE_KEYBOARD, 0xE3 | 0xE7) => Some(CGEventFlags::CGEventFlagCommand),
            _ => None,
        };
        if let Some(f) = flag {
            self.mod_flags.set(f, pressed);
        }
        let src = Self::source()?;
        if let Ok(ev) = CGEvent::new_keyboard_event(src, keycode, pressed) {
            ev.set_flags(self.mod_flags);
            ev.post(CGEventTapLocation::HID);
        }
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), String> {
        let src = Self::source()?;
        for keycode in self.pressed_keys.drain() {
            if let Ok(ev) = CGEvent::new_keyboard_event(src.clone(), keycode, false) {
                ev.post(CGEventTapLocation::HID);
            }
        }
        self.mod_flags = CGEventFlags::empty();
        let buttons: Vec<MouseButton> = self.pressed_buttons.drain().collect();
        for btn in buttons {
            let _ = self.button(btn, false);
        }
        Ok(())
    }

    fn wake_display(&mut self) {
        let _ = self.motion_rel(0, 0);
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.sleep.set_active(active);
    }

    fn needs_client_key_repeat(&self) -> bool {
        true
    }

    fn stop(&mut self) {
        let _ = self.release_all();
        self.sleep.set_active(false);
    }
}
