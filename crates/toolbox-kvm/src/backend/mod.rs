//! Platform capture & emulation backend abstractions plus deterministic fake
//! backends for offline testing.

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod linux_wayland;
#[cfg(target_os = "linux")]
pub mod linux_x11;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use crate::protocol::{DisplayRect, Edge, MouseButton};
use crate::topology::EdgeSegment;
use std::sync::{Arc, Mutex, mpsc::Sender};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub backend_name: String,
    pub elevated_service: bool,
    pub permission_ok: bool,
    pub permission_hint: Option<String>,
}

impl Default for PlatformCapabilities {
    fn default() -> Self {
        Self {
            backend_name: "noop".into(),
            elevated_service: false,
            permission_ok: true,
            permission_hint: None,
        }
    }
}

/// Events emitted by a Hub [`CaptureBackend`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    EdgeCrossed {
        capture_id: u64,
        edge: Edge,
        norm_pos_q16: u16,
        lock_state: u8,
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
    DisplaysChanged(Vec<DisplayRect>),
    /// Compositor or OS force-cancelled capture (e.g. Escape/portal disable).
    /// When `capture_id` is `Some(id)`, only that specific capture activation
    /// was cancelled so stale notifications never tear down a newer session.
    CaptureCancelled {
        capture_id: Option<u64>,
    },
    BackendError(String),
}

/// Hub-side OS input capture interface.
pub trait CaptureBackend: Send {
    fn capabilities(&self) -> PlatformCapabilities;
    fn displays(&self) -> Vec<DisplayRect>;
    fn start(&mut self, events: Sender<CaptureEvent>) -> Result<(), String>;
    fn set_barriers(&mut self, barriers: Vec<EdgeSegment>) -> Result<(), String>;
    fn begin_capture(&mut self) -> Result<(), String>;
    fn release_capture(
        &mut self,
        warp_x: i32,
        warp_y: i32,
        capture_id: Option<u64>,
    ) -> Result<(), String>;
    fn set_prevent_sleep(&mut self, active: bool);
    fn stop(&mut self);
}

/// Events emitted by a Client [`EmulateBackend`] back to the KVM service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmulateEvent {
    LeaveRequested { exit_edge: Edge, norm_pos_q16: u16 },
    DisplaysChanged(Vec<DisplayRect>),
    BackendError(String),
}

/// Client-side OS input injection interface.
pub trait EmulateBackend: Send {
    fn capabilities(&self) -> PlatformCapabilities;
    fn displays(&self) -> Vec<DisplayRect>;
    fn start(&mut self, events: Sender<EmulateEvent>) -> Result<(), String>;
    fn enter(&mut self, entry_edge: Edge, norm_pos_q16: u16, lock_state: u8) -> Result<(), String>;
    fn leave(&mut self) -> Result<(), String>;
    fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Result<(), String>;
    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String>;
    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String>;
    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String>;
    fn release_all(&mut self) -> Result<(), String>;
    fn wake_display(&mut self);
    fn set_prevent_sleep(&mut self, active: bool);
    /// Whether the target OS does not auto-repeat held injected keys (true on
    /// Windows `SendInput` and macOS `CGEventPost`; false on Linux Wayland/X11).
    fn needs_client_key_repeat(&self) -> bool {
        false
    }
    /// OS keyboard auto-repeat `(initial_delay, repeat_interval)` when
    /// [`Self::needs_client_key_repeat`] is `true`.
    fn key_repeat_params(&self) -> (Duration, Duration) {
        (Duration::from_millis(500), Duration::from_millis(33))
    }
    fn stop(&mut self);
}

/// Deterministic in-memory capture backend for unit & loopback integration tests.
#[derive(Clone, Default)]
pub struct FakeCaptureBackend {
    state: Arc<Mutex<FakeCaptureState>>,
}

#[derive(Default)]
struct FakeCaptureState {
    displays: Vec<DisplayRect>,
    tx: Option<Sender<CaptureEvent>>,
    barriers: Vec<EdgeSegment>,
    captured: bool,
    active_capture_id: Option<u64>,
    last_release: Option<(i32, i32)>,
    release_count: usize,
    fail_begin_capture: bool,
    prevent_sleep: bool,
}

impl FakeCaptureBackend {
    pub fn new(displays: Vec<DisplayRect>) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeCaptureState {
                displays,
                ..Default::default()
            })),
        }
    }

    pub fn emit(&self, event: CaptureEvent) {
        if let CaptureEvent::EdgeCrossed { capture_id, .. } = &event {
            let mut s = self.state.lock().unwrap();
            s.captured = true;
            s.active_capture_id = Some(*capture_id);
        }
        if let Some(tx) = self.state.lock().unwrap().tx.clone() {
            let _ = tx.send(event);
        }
    }

    pub fn set_fail_begin_capture(&self, fail: bool) {
        self.state.lock().unwrap().fail_begin_capture = fail;
    }

    pub fn is_captured(&self) -> bool {
        self.state.lock().unwrap().captured
    }

    pub fn barriers(&self) -> Vec<EdgeSegment> {
        self.state.lock().unwrap().barriers.clone()
    }

    pub fn last_release(&self) -> Option<(i32, i32)> {
        self.state.lock().unwrap().last_release
    }

    pub fn release_count(&self) -> usize {
        self.state.lock().unwrap().release_count
    }
}

impl CaptureBackend for FakeCaptureBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "fake-capture".into(),
            ..Default::default()
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        self.state.lock().unwrap().displays.clone()
    }

    fn start(&mut self, events: Sender<CaptureEvent>) -> Result<(), String> {
        self.state.lock().unwrap().tx = Some(events);
        Ok(())
    }

    fn set_barriers(&mut self, barriers: Vec<EdgeSegment>) -> Result<(), String> {
        self.state.lock().unwrap().barriers = barriers;
        Ok(())
    }

    fn begin_capture(&mut self) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        if s.fail_begin_capture {
            return Err("programmatic capture unsupported".into());
        }
        s.captured = true;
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
            && s.active_capture_id.is_some_and(|cur| cur != expected)
        {
            return Ok(());
        }
        s.captured = false;
        s.active_capture_id = None;
        s.last_release = Some((warp_x, warp_y));
        s.release_count += 1;
        Ok(())
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.state.lock().unwrap().prevent_sleep = active;
    }

    fn stop(&mut self) {
        let mut s = self.state.lock().unwrap();
        s.captured = false;
        s.active_capture_id = None;
        s.tx = None;
    }
}

/// Recorded emulation action in [`FakeEmulateBackend`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmulatedOp {
    Enter(Edge, u16, u8),
    Leave,
    MotionRel(i32, i32),
    Button(MouseButton, bool),
    Scroll(i32, i32),
    Key(u8, u16, bool),
    ReleaseAll,
    WakeDisplay,
}

#[derive(Clone, Default)]
pub struct FakeEmulateBackend {
    state: Arc<Mutex<FakeEmulateState>>,
}

#[derive(Default)]
struct FakeEmulateState {
    displays: Vec<DisplayRect>,
    tx: Option<Sender<EmulateEvent>>,
    ops: Vec<EmulatedOp>,
    prevent_sleep: bool,
    client_key_repeat: Option<(Duration, Duration)>,
}

impl FakeEmulateBackend {
    pub fn new(displays: Vec<DisplayRect>) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeEmulateState {
                displays,
                ..Default::default()
            })),
        }
    }

    pub fn set_client_key_repeat(&self, params: Option<(Duration, Duration)>) {
        self.state.lock().unwrap().client_key_repeat = params;
    }

    pub fn emit(&self, event: EmulateEvent) {
        if let Some(tx) = self.state.lock().unwrap().tx.clone() {
            let _ = tx.send(event);
        }
    }

    pub fn ops(&self) -> Vec<EmulatedOp> {
        self.state.lock().unwrap().ops.clone()
    }
}

impl EmulateBackend for FakeEmulateBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "fake-emulate".into(),
            ..Default::default()
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        self.state.lock().unwrap().displays.clone()
    }

    fn start(&mut self, events: Sender<EmulateEvent>) -> Result<(), String> {
        self.state.lock().unwrap().tx = Some(events);
        Ok(())
    }

    fn enter(&mut self, entry_edge: Edge, norm_pos_q16: u16, lock_state: u8) -> Result<(), String> {
        self.state.lock().unwrap().ops.push(EmulatedOp::Enter(
            entry_edge,
            norm_pos_q16,
            lock_state,
        ));
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        self.state.lock().unwrap().ops.push(EmulatedOp::Leave);
        Ok(())
    }

    fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .ops
            .push(EmulatedOp::MotionRel(dx_fp16, dy_fp16));
        Ok(())
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .ops
            .push(EmulatedOp::Button(button, pressed));
        Ok(())
    }

    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .ops
            .push(EmulatedOp::Scroll(dx_v120, dy_v120));
        Ok(())
    }

    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .ops
            .push(EmulatedOp::Key(usage_page, usage, pressed));
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), String> {
        self.state.lock().unwrap().ops.push(EmulatedOp::ReleaseAll);
        Ok(())
    }

    fn wake_display(&mut self) {
        self.state.lock().unwrap().ops.push(EmulatedOp::WakeDisplay);
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.state.lock().unwrap().prevent_sleep = active;
    }

    fn needs_client_key_repeat(&self) -> bool {
        self.state.lock().unwrap().client_key_repeat.is_some()
    }

    fn key_repeat_params(&self) -> (Duration, Duration) {
        self.state
            .lock()
            .unwrap()
            .client_key_repeat
            .unwrap_or((Duration::from_millis(500), Duration::from_millis(33)))
    }

    fn stop(&mut self) {
        self.state.lock().unwrap().tx = None;
    }
}

pub fn platform_capture_backend(prefer_elevated: bool) -> Result<Box<dyn CaptureBackend>, String> {
    #[cfg(target_os = "linux")]
    {
        let _ = prefer_elevated;
        linux::capture_backend()
    }
    #[cfg(windows)]
    {
        let _ = prefer_elevated;
        Ok(Box::new(windows::WindowsCaptureBackend::new()?))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = prefer_elevated;
        Ok(Box::new(macos::MacosCaptureBackend::new()?))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = prefer_elevated;
        Err("unsupported platform for KVM capture".into())
    }
}

pub fn platform_emulate_backend(prefer_elevated: bool) -> Result<Box<dyn EmulateBackend>, String> {
    #[cfg(target_os = "linux")]
    {
        let _ = prefer_elevated;
        linux::emulate_backend()
    }
    #[cfg(windows)]
    {
        Ok(Box::new(windows::WindowsEmulateBackend::new(
            prefer_elevated,
        )?))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = prefer_elevated;
        Ok(Box::new(macos::MacosEmulateBackend::new()?))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = prefer_elevated;
        Err("unsupported platform for KVM emulation".into())
    }
}
