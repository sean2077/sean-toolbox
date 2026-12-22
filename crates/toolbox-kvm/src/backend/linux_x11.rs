//! Linux X11 KVM backend (`x11rb` + RandR + XFixes + XTest).
//!
//! Serves X11 desktops and enables deterministic dual-Xvfb end-to-end tests in CI.

use crate::backend::{
    CaptureBackend, CaptureEvent, EmulateBackend, EmulateEvent, PlatformCapabilities,
    linux::ScreenSaverInhibitor,
};
use crate::hid::{evdev_to_hid, hid_to_evdev};
use crate::protocol::{DisplayRect, Edge, MouseButton, f64_to_fp16, fp16_to_f64};
use crate::topology::{
    EdgeSegment, clamp_to_displays, detect_exit_edges, norm_q16_to_position, position_to_norm_q16,
    primary_display_center,
};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event as XEvent, randr, xfixes,
        xproto::{self, ConnectionExt as _, EventMask, GrabMode, Window},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

const X11_KEYCODE_OFFSET: u32 = 8;
const ENTRY_EDGE_GRACE: Duration = Duration::from_millis(120);

fn query_x11_displays(
    conn: &RustConnection,
    root: Window,
    screen_w: u16,
    screen_h: u16,
) -> Vec<DisplayRect> {
    let mut displays = Vec::new();
    if let Ok(cookie) = randr::get_screen_resources_current(conn, root)
        && let Ok(res) = cookie.reply()
    {
        let primary_out = randr::get_output_primary(conn, root)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.output)
            .unwrap_or(0);
        for output in res.outputs {
            if let Ok(oc) = randr::get_output_info(conn, output, res.config_timestamp)
                && let Ok(info) = oc.reply()
                && info.crtc != 0
                && let Ok(cc) = randr::get_crtc_info(conn, info.crtc, res.config_timestamp)
                && let Ok(crtc) = cc.reply()
                && crtc.width > 0
                && crtc.height > 0
            {
                let name = String::from_utf8_lossy(&info.name).into_owned();
                displays.push(DisplayRect {
                    name: if name.is_empty() {
                        format!("X11-{output}")
                    } else {
                        name
                    },
                    x: i32::from(crtc.x),
                    y: i32::from(crtc.y),
                    width: u32::from(crtc.width),
                    height: u32::from(crtc.height),
                    scale_pct: 100,
                    primary: output == primary_out,
                });
            }
        }
    }
    if displays.is_empty() {
        displays.push(DisplayRect {
            name: "X11-0".into(),
            x: 0,
            y: 0,
            width: u32::from(screen_w).max(1),
            height: u32::from(screen_h).max(1),
            scale_pct: 100,
            primary: true,
        });
    } else if !displays.iter().any(|d| d.primary) {
        displays[0].primary = true;
    }
    displays
}

fn x11_button_to_mouse(detail: u8) -> Option<MouseButton> {
    match detail {
        1 => Some(MouseButton::Left),
        2 => Some(MouseButton::Middle),
        3 => Some(MouseButton::Right),
        8 => Some(MouseButton::Back),
        9 => Some(MouseButton::Forward),
        _ => None,
    }
}

fn mouse_to_x11_button(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::Back => 8,
        MouseButton::Forward => 9,
    }
}

enum X11CapCmd {
    SetBarriers(Vec<EdgeSegment>),
    BeginCapture,
    ReleaseCapture {
        x: i32,
        y: i32,
        capture_id: Option<u64>,
    },
    Stop,
}

pub struct X11CaptureBackend {
    display_name: Option<String>,
    displays: Arc<Mutex<Vec<DisplayRect>>>,
    cmd_tx: Option<Sender<X11CapCmd>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    inhibitor: ScreenSaverInhibitor,
}

impl X11CaptureBackend {
    pub fn new(display_name: Option<String>) -> Result<Self, String> {
        let (conn, screen_num) = RustConnection::connect(display_name.as_deref())
            .map_err(|e| format!("X11 connect failed: {e}"))?;
        let screen = &conn.setup().roots[screen_num];
        let displays = query_x11_displays(
            &conn,
            screen.root,
            screen.width_in_pixels,
            screen.height_in_pixels,
        );
        Ok(Self {
            display_name,
            displays: Arc::new(Mutex::new(displays)),
            cmd_tx: None,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            inhibitor: ScreenSaverInhibitor::new(),
        })
    }
}

impl CaptureBackend for X11CaptureBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "linux-x11".into(),
            elevated_service: false,
            permission_ok: true,
            permission_hint: None,
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        self.displays.lock().unwrap().clone()
    }

    fn start(&mut self, events: Sender<CaptureEvent>) -> Result<(), String> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let display_name = self.display_name.clone();
        let displays_shared = self.displays.clone();
        let stop = self.stop.clone();
        let handle = thread::Builder::new()
            .name("kvm-x11-capture".into())
            .spawn(move || {
                x11_capture_loop(display_name, displays_shared, events, cmd_rx, stop);
            })
            .map_err(|e| format!("spawn X11 capture thread: {e}"))?;
        self.cmd_tx = Some(cmd_tx);
        self.thread = Some(handle);
        Ok(())
    }

    fn set_barriers(&mut self, barriers: Vec<EdgeSegment>) -> Result<(), String> {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(X11CapCmd::SetBarriers(barriers));
        }
        Ok(())
    }

    fn begin_capture(&mut self) -> Result<(), String> {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(X11CapCmd::BeginCapture);
        }
        Ok(())
    }

    fn release_capture(
        &mut self,
        warp_x: i32,
        warp_y: i32,
        capture_id: Option<u64>,
    ) -> Result<(), String> {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(X11CapCmd::ReleaseCapture {
                x: warp_x,
                y: warp_y,
                capture_id,
            });
        }
        Ok(())
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.inhibitor.set_active(active);
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(X11CapCmd::Stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.inhibitor.set_active(false);
    }
}

fn x11_capture_loop(
    display_name: Option<String>,
    displays_shared: Arc<Mutex<Vec<DisplayRect>>>,
    events: Sender<CaptureEvent>,
    cmd_rx: Receiver<X11CapCmd>,
    stop: Arc<AtomicBool>,
) {
    let Ok((conn, screen_num)) = RustConnection::connect(display_name.as_deref()) else {
        let _ = events.send(CaptureEvent::BackendError("X11 connect failed".into()));
        return;
    };
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let _ = xfixes::query_version(&conn, 5, 0);

    let mut barriers: Vec<EdgeSegment> = Vec::new();
    let mut captured = false;
    let mut next_capture_id: u64 = 1;
    let mut active_capture_id: Option<u64> = None;
    let mut center = primary_display_center(&displays_shared.lock().unwrap());

    let grab = |conn: &RustConnection, center: (i32, i32)| -> bool {
        let mask = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
        let ptr_ok = conn
            .grab_pointer(
                false,
                root,
                mask,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                x11rb::NONE,
                x11rb::NONE,
                x11rb::CURRENT_TIME,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        let kbd_ok = conn
            .grab_keyboard(
                false,
                root,
                x11rb::CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        if ptr_ok && kbd_ok {
            let _ = xfixes::hide_cursor(conn, root);
            let _ = conn.warp_pointer(
                x11rb::NONE,
                root,
                0,
                0,
                0,
                0,
                center.0 as i16,
                center.1 as i16,
            );
            let _ = conn.flush();
            true
        } else {
            let _ = conn.ungrab_pointer(x11rb::CURRENT_TIME);
            let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
            let _ = conn.flush();
            false
        }
    };

    let ungrab = |conn: &RustConnection, x: i32, y: i32| {
        let _ = conn.ungrab_pointer(x11rb::CURRENT_TIME);
        let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
        let _ = xfixes::show_cursor(conn, root);
        let _ = conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x as i16, y as i16);
        let _ = conn.flush();
    };

    while !stop.load(Ordering::Acquire) {
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                X11CapCmd::SetBarriers(b) => barriers = b,
                X11CapCmd::BeginCapture => {
                    if !captured {
                        center = primary_display_center(&displays_shared.lock().unwrap());
                        captured = grab(&conn, center);
                        if captured {
                            let cid = next_capture_id;
                            next_capture_id = next_capture_id.wrapping_add(1).max(1);
                            active_capture_id = Some(cid);
                        }
                    }
                }
                X11CapCmd::ReleaseCapture { x, y, capture_id } => {
                    if captured
                        && capture_id.is_none_or(|expected| active_capture_id == Some(expected))
                    {
                        captured = false;
                        active_capture_id = None;
                        ungrab(&conn, x, y);
                    }
                }
                X11CapCmd::Stop => {
                    if captured {
                        ungrab(&conn, center.0, center.1);
                    }
                    return;
                }
            }
        }

        if captured {
            while let Ok(Some(ev)) = conn.poll_for_event() {
                match ev {
                    XEvent::MotionNotify(m) => {
                        let dx = i32::from(m.root_x) - center.0;
                        let dy = i32::from(m.root_y) - center.1;
                        if dx != 0 || dy != 0 {
                            let _ = events.send(CaptureEvent::PointerMotionRel {
                                dx_fp16: f64_to_fp16(f64::from(dx)),
                                dy_fp16: f64_to_fp16(f64::from(dy)),
                            });
                            let _ = conn.warp_pointer(
                                x11rb::NONE,
                                root,
                                0,
                                0,
                                0,
                                0,
                                center.0 as i16,
                                center.1 as i16,
                            );
                            let _ = conn.flush();
                        }
                    }
                    XEvent::ButtonPress(b) => match b.detail {
                        4 => {
                            let _ = events.send(CaptureEvent::PointerScroll {
                                dx_v120: 0,
                                dy_v120: 120,
                            });
                        }
                        5 => {
                            let _ = events.send(CaptureEvent::PointerScroll {
                                dx_v120: 0,
                                dy_v120: -120,
                            });
                        }
                        6 => {
                            let _ = events.send(CaptureEvent::PointerScroll {
                                dx_v120: -120,
                                dy_v120: 0,
                            });
                        }
                        7 => {
                            let _ = events.send(CaptureEvent::PointerScroll {
                                dx_v120: 120,
                                dy_v120: 0,
                            });
                        }
                        d => {
                            if let Some(btn) = x11_button_to_mouse(d) {
                                let _ = events.send(CaptureEvent::PointerButton {
                                    button: btn,
                                    pressed: true,
                                });
                            }
                        }
                    },
                    XEvent::ButtonRelease(b) => {
                        if let Some(btn) = x11_button_to_mouse(b.detail) {
                            let _ = events.send(CaptureEvent::PointerButton {
                                button: btn,
                                pressed: false,
                            });
                        }
                    }
                    XEvent::KeyPress(k) => {
                        if let Some(evdev) = u32::from(k.detail).checked_sub(X11_KEYCODE_OFFSET)
                            && let Some((page, usage)) = evdev_to_hid(evdev)
                        {
                            let _ = events.send(CaptureEvent::KeyEvent {
                                usage_page: page,
                                usage,
                                pressed: true,
                            });
                        }
                    }
                    XEvent::KeyRelease(k) => {
                        if let Some(evdev) = u32::from(k.detail).checked_sub(X11_KEYCODE_OFFSET)
                            && let Some((page, usage)) = evdev_to_hid(evdev)
                        {
                            let _ = events.send(CaptureEvent::KeyEvent {
                                usage_page: page,
                                usage,
                                pressed: false,
                            });
                        }
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(4));
        } else {
            if !barriers.is_empty()
                && let Ok(cookie) = conn.query_pointer(root)
                && let Ok(reply) = cookie.reply()
            {
                let dragging = (u16::from(reply.mask)
                    & (u16::from(xproto::KeyButMask::BUTTON1)
                        | u16::from(xproto::KeyButMask::BUTTON2)
                        | u16::from(xproto::KeyButMask::BUTTON3)))
                    != 0;
                if dragging {
                    thread::sleep(Duration::from_millis(12));
                    continue;
                }
                let px = i32::from(reply.root_x);
                let py = i32::from(reply.root_y);
                let hit = barriers.iter().find(|seg| match seg.edge {
                    Edge::Left => px <= seg.x1 && py >= seg.y1 && py <= seg.y2,
                    Edge::Right => px >= seg.x1 - 1 && py >= seg.y1 && py <= seg.y2,
                    Edge::Top => py <= seg.y1 && px >= seg.x1 && px <= seg.x2,
                    Edge::Bottom => py >= seg.y1 - 1 && px >= seg.x1 && px <= seg.x2,
                });
                if let Some(seg) = hit {
                    let displays = displays_shared.lock().unwrap().clone();
                    let norm = position_to_norm_q16(&displays, seg.edge, None, px, py);
                    center = primary_display_center(&displays);
                    if grab(&conn, center) {
                        captured = true;
                        let cid = next_capture_id;
                        next_capture_id = next_capture_id.wrapping_add(1).max(1);
                        active_capture_id = Some(cid);
                        let _ = events.send(CaptureEvent::EdgeCrossed {
                            capture_id: cid,
                            edge: seg.edge,
                            norm_pos_q16: norm,
                            lock_state: 0,
                        });
                    }
                }
            }
            thread::sleep(Duration::from_millis(12));
        }
    }
    if captured {
        ungrab(&conn, center.0, center.1);
    }
}

// ---------------------------------------------------------------------------
// X11 Emulate backend

pub struct X11EmulateBackend {
    conn: RustConnection,
    root: Window,
    displays: Vec<DisplayRect>,
    events: Option<Sender<EmulateEvent>>,
    cursor_x: f64,
    cursor_y: f64,
    entry_guard: Option<(Edge, Instant)>,
    active: bool,
    pressed_keys: HashSet<u8>,
    pressed_buttons: HashSet<u8>,
    scroll_acc_x: i32,
    scroll_acc_y: i32,
    inhibitor: ScreenSaverInhibitor,
}

impl X11EmulateBackend {
    pub fn new(display_name: Option<String>) -> Result<Self, String> {
        let (conn, screen_num) = RustConnection::connect(display_name.as_deref())
            .map_err(|e| format!("X11 connect failed: {e}"))?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let _ = xfixes::query_version(&conn, 5, 0);
        let displays =
            query_x11_displays(&conn, root, screen.width_in_pixels, screen.height_in_pixels);
        let (cx, cy) = primary_display_center(&displays);
        Ok(Self {
            conn,
            root,
            displays,
            events: None,
            cursor_x: f64::from(cx),
            cursor_y: f64::from(cy),
            entry_guard: None,
            active: false,
            pressed_keys: HashSet::new(),
            pressed_buttons: HashSet::new(),
            scroll_acc_x: 0,
            scroll_acc_y: 0,
            inhibitor: ScreenSaverInhibitor::new(),
        })
    }

    fn bounds(&self) -> (i32, i32, i32, i32) {
        let min_x = self.displays.iter().map(|d| d.x).min().unwrap_or(0);
        let min_y = self.displays.iter().map(|d| d.y).min().unwrap_or(0);
        let max_x = self.displays.iter().map(|d| d.right()).max().unwrap_or(1) - 1;
        let max_y = self.displays.iter().map(|d| d.bottom()).max().unwrap_or(1) - 1;
        (min_x, min_y, max_x.max(min_x), max_y.max(min_y))
    }
}

impl EmulateBackend for X11EmulateBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "linux-x11".into(),
            elevated_service: false,
            permission_ok: true,
            permission_hint: None,
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        self.displays.clone()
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
        let (x, y) = norm_q16_to_position(&self.displays, entry_edge, None, norm_pos_q16);
        self.cursor_x = f64::from(x);
        self.cursor_y = f64::from(y);
        self.entry_guard = Some((entry_edge, Instant::now()));
        self.scroll_acc_x = 0;
        self.scroll_acc_y = 0;
        self.active = true;
        let _ = xfixes::show_cursor(&self.conn, self.root);
        let _ = self
            .conn
            .warp_pointer(x11rb::NONE, self.root, 0, 0, 0, 0, x as i16, y as i16);
        self.conn.flush().map_err(|e| e.to_string())
    }

    fn leave(&mut self) -> Result<(), String> {
        self.entry_guard = None;
        self.scroll_acc_x = 0;
        self.scroll_acc_y = 0;
        self.release_all()?;
        self.active = false;
        let _ = xfixes::hide_cursor(&self.conn, self.root);
        self.conn.flush().map_err(|e| e.to_string())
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
        let (clamped_x, clamped_y) = clamp_to_displays(
            &self.displays,
            nx.clamp(f64::from(min_x), f64::from(max_x)),
            ny.clamp(f64::from(min_y), f64::from(max_y)),
        );
        self.cursor_x = clamped_x;
        self.cursor_y = clamped_y;

        if exit_count > 0
            && let Some(tx) = &self.events
        {
            for exit_edge in exits.into_iter().take(exit_count).flatten() {
                let norm = position_to_norm_q16(
                    &self.displays,
                    exit_edge,
                    None,
                    clamped_x.round() as i32,
                    clamped_y.round() as i32,
                );
                let _ = tx.send(EmulateEvent::LeaveRequested {
                    exit_edge,
                    norm_pos_q16: norm,
                });
            }
        }

        let _ = self.conn.xtest_fake_input(
            xproto::MOTION_NOTIFY_EVENT,
            0,
            x11rb::CURRENT_TIME,
            self.root,
            clamped_x.round() as i16,
            clamped_y.round() as i16,
            0,
        );
        self.conn.flush().map_err(|e| e.to_string())
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String> {
        let detail = mouse_to_x11_button(button);
        if pressed {
            self.pressed_buttons.insert(detail);
        } else {
            self.pressed_buttons.remove(&detail);
        }
        let kind = if pressed {
            xproto::BUTTON_PRESS_EVENT
        } else {
            xproto::BUTTON_RELEASE_EVENT
        };
        let _ = self
            .conn
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, 0, 0, 0);
        self.conn.flush().map_err(|e| e.to_string())
    }

    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String> {
        let click = |detail: u8, count: i32| {
            for _ in 0..count.min(16) {
                let _ = self.conn.xtest_fake_input(
                    xproto::BUTTON_PRESS_EVENT,
                    detail,
                    x11rb::CURRENT_TIME,
                    self.root,
                    0,
                    0,
                    0,
                );
                let _ = self.conn.xtest_fake_input(
                    xproto::BUTTON_RELEASE_EVENT,
                    detail,
                    x11rb::CURRENT_TIME,
                    self.root,
                    0,
                    0,
                    0,
                );
            }
        };
        if dy_v120 != 0 {
            self.scroll_acc_y = self.scroll_acc_y.saturating_add(dy_v120);
            let steps = self.scroll_acc_y / 120;
            if steps != 0 {
                self.scroll_acc_y -= steps * 120;
                click(if steps > 0 { 4 } else { 5 }, steps.abs());
            }
        }
        if dx_v120 != 0 {
            self.scroll_acc_x = self.scroll_acc_x.saturating_add(dx_v120);
            let steps = self.scroll_acc_x / 120;
            if steps != 0 {
                self.scroll_acc_x -= steps * 120;
                click(if steps > 0 { 7 } else { 6 }, steps.abs());
            }
        }
        self.conn.flush().map_err(|e| e.to_string())
    }

    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String> {
        let Some(evdev) = hid_to_evdev(usage_page, usage) else {
            return Ok(());
        };
        let Some(keycode) = u8::try_from(evdev + X11_KEYCODE_OFFSET).ok() else {
            return Ok(());
        };
        if pressed {
            self.pressed_keys.insert(keycode);
        } else {
            self.pressed_keys.remove(&keycode);
        }
        let kind = if pressed {
            xproto::KEY_PRESS_EVENT
        } else {
            xproto::KEY_RELEASE_EVENT
        };
        let _ = self
            .conn
            .xtest_fake_input(kind, keycode, x11rb::CURRENT_TIME, self.root, 0, 0, 0);
        self.conn.flush().map_err(|e| e.to_string())
    }

    fn release_all(&mut self) -> Result<(), String> {
        for keycode in self.pressed_keys.drain() {
            let _ = self.conn.xtest_fake_input(
                xproto::KEY_RELEASE_EVENT,
                keycode,
                x11rb::CURRENT_TIME,
                self.root,
                0,
                0,
                0,
            );
        }
        for detail in self.pressed_buttons.drain() {
            let _ = self.conn.xtest_fake_input(
                xproto::BUTTON_RELEASE_EVENT,
                detail,
                x11rb::CURRENT_TIME,
                self.root,
                0,
                0,
                0,
            );
        }
        self.conn.flush().map_err(|e| e.to_string())
    }

    fn wake_display(&mut self) {
        let _ = self.conn.force_screen_saver(xproto::ScreenSaver::RESET);
        let _ = self.conn.flush();
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.inhibitor.set_active(active);
    }

    fn stop(&mut self) {
        let _ = self.release_all();
        let _ = xfixes::show_cursor(&self.conn, self.root);
        let _ = self.conn.flush();
        self.inhibitor.set_active(false);
    }
}
