//! Linux Wayland KVM backend using pure Rust `zbus` (XDG Desktop Portal
//! `InputCapture` + `RemoteDesktop`) and `reis` (`libei` protocol).
//!
//! Incorporates lessons from Deskflow's Wayland bugs:
//! - Zero GLib / `GMainContext` dependency
//! - Monotonic `zone_generation` guard on `ZonesChanged` so stale replies never
//!   corrupt barriers, plus automatic barrier re-arming after monitor changes
//! - `persist_mode = 2` `restore_token` storage so KWin does not re-prompt on
//!   every restart.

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
use reis::{
    PendingRequestResult, ei,
    event::{Device, DeviceCapability, EiEvent, EiEventConverter},
    handshake::ei_handshake_blocking,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::{
        io::{AsRawFd, OwnedFd},
        net::UnixStream,
    },
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zbus::{
    blocking::{Connection, MessageIterator, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const INPUT_CAPTURE_IFACE: &str = "org.freedesktop.portal.InputCapture";
const REMOTE_DESKTOP_IFACE: &str = "org.freedesktop.portal.RemoteDesktop";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";

// Linux input-event-codes.h mouse buttons.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_SIDE: u32 = 0x113;
const BTN_EXTRA: u32 = 0x114;

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_token(prefix: &str) -> String {
    let n = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    format!("st_{prefix}_{pid}_{n}")
}

fn evdev_button_to_mouse(code: u32) -> Option<MouseButton> {
    match code {
        BTN_LEFT => Some(MouseButton::Left),
        BTN_RIGHT => Some(MouseButton::Right),
        BTN_MIDDLE => Some(MouseButton::Middle),
        BTN_SIDE => Some(MouseButton::Back),
        BTN_EXTRA => Some(MouseButton::Forward),
        _ => None,
    }
}

fn mouse_to_evdev_button(btn: MouseButton) -> u32 {
    match btn {
        MouseButton::Left => BTN_LEFT,
        MouseButton::Right => BTN_RIGHT,
        MouseButton::Middle => BTN_MIDDLE,
        MouseButton::Back => BTN_SIDE,
        MouseButton::Forward => BTN_EXTRA,
    }
}

fn monotonic_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(dir);
        if p.is_absolute() {
            return p.join("sean-toolbox");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local/state")
            .join("sean-toolbox");
    }
    std::env::temp_dir().join("sean-toolbox")
}

fn load_restore_token(file_name: &str) -> Option<String> {
    let path = state_dir().join(file_name);
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn save_restore_token(file_name: &str, token: &str) {
    if token.trim().is_empty() {
        return;
    }
    let path = state_dir().join(file_name);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    use std::os::unix::fs::OpenOptionsExt;
    opts.mode(0o600);
    if let Ok(mut file) = opts.open(&path) {
        use std::io::Write;
        let _ = file.write_all(token.trim().as_bytes());
    }
}

fn request_path_for(conn: &Connection, handle_token: &str) -> Result<String, String> {
    let unique = conn
        .unique_name()
        .ok_or_else(|| "D-Bus connection has no unique name".to_owned())?;
    let sender = unique.as_str().trim_start_matches(':').replace('.', "_");
    Ok(format!(
        "/org/freedesktop/portal/desktop/request/{sender}/{handle_token}"
    ))
}

/// Subscribe to `org.freedesktop.portal.Request::Response` on the predicted
/// request path BEFORE invoking `call`, then wait for the portal response dict.
fn portal_request(
    conn: &Connection,
    handle_token: &str,
    call: impl FnOnce() -> Result<OwnedObjectPath, String>,
) -> Result<HashMap<String, OwnedValue>, String> {
    let expected_path = request_path_for(conn, handle_token)?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(REQUEST_IFACE)
        .map_err(|e| e.to_string())?
        .member("Response")
        .map_err(|e| e.to_string())?
        .path(expected_path.as_str())
        .map_err(|e| e.to_string())?
        .build();
    let mut iter = MessageIterator::for_match_rule(rule, conn, Some(4))
        .map_err(|e| format!("subscribe portal response: {e}"))?;

    let _actual_path = call()?;

    if let Some(msg) = iter.by_ref().next() {
        let msg = msg.map_err(|e| format!("read portal response: {e}"))?;
        let (code, results): (u32, HashMap<String, OwnedValue>) = msg
            .body()
            .deserialize()
            .map_err(|e| format!("decode portal response: {e}"))?;
        return match code {
            0 => Ok(results),
            1 => Err("Wayland portal request cancelled by user".into()),
            other => Err(format!("Wayland portal request failed (code {other})")),
        };
    }
    Err("D-Bus stream ended while waiting for Wayland portal response".into())
}

fn parse_zones(results: &HashMap<String, OwnedValue>) -> (u32, Vec<DisplayRect>) {
    let zone_set = results
        .get("zone_set")
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let mut displays = Vec::new();
    if let Some(zones_val) = results.get("zones")
        && let Ok(zones) = Vec::<(u32, u32, i32, i32)>::try_from(zones_val.clone())
    {
        for (idx, (w, h, x, y)) in zones.into_iter().enumerate() {
            if w > 0 && h > 0 {
                displays.push(DisplayRect {
                    name: format!("wayland-zone-{idx}"),
                    x,
                    y,
                    width: w,
                    height: h,
                    scale_pct: 100,
                    primary: idx == 0,
                });
            }
        }
    }
    (zone_set, displays)
}

fn poll_fd_readable(fd: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & libc::POLLIN) != 0
}

// ---------------------------------------------------------------------------
// Wayland Capture Backend (Hub)

const ENTRY_EDGE_GRACE: Duration = Duration::from_millis(120);

enum WaylandCapCmd {
    SetBarriers(Vec<EdgeSegment>),
    ReleaseCapture {
        warp_x: i32,
        warp_y: i32,
        capture_id: Option<u64>,
    },
    Stop,
}

enum PortalSignal {
    Activated {
        activation_id: u32,
        barrier_id: u32,
        cursor: (f64, f64),
    },
    Deactivated {
        activation_id: Option<u32>,
    },
    Disabled,
    ZonesChanged,
}

enum CapLoopMsg {
    Cmd(WaylandCapCmd),
    Sig(u64, PortalSignal),
    EisDisconnected(u64, String),
}

pub struct WaylandCaptureBackend {
    displays: Arc<Mutex<Vec<DisplayRect>>>,
    permission_ok: Arc<AtomicBool>,
    permission_hint: Arc<Mutex<Option<String>>>,
    loop_tx: Option<Sender<CapLoopMsg>>,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
    inhibitor: ScreenSaverInhibitor,
}

impl WaylandCaptureBackend {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            displays: Arc::new(Mutex::new(Vec::new())),
            permission_ok: Arc::new(AtomicBool::new(false)),
            permission_hint: Arc::new(Mutex::new(Some(
                "等待 Wayland InputCapture Portal 授权".into(),
            ))),
            loop_tx: None,
            stop: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
            inhibitor: ScreenSaverInhibitor::new(),
        })
    }
}

impl CaptureBackend for WaylandCaptureBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "linux-wayland-portal".into(),
            elevated_service: false,
            permission_ok: self.permission_ok.load(Ordering::Acquire),
            permission_hint: self.permission_hint.lock().unwrap().clone(),
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        self.displays.lock().unwrap().clone()
    }

    fn start(&mut self, events: Sender<CaptureEvent>) -> Result<(), String> {
        let (loop_tx, loop_rx) = mpsc::channel();
        let displays = self.displays.clone();
        let permission_ok = self.permission_ok.clone();
        let permission_hint = self.permission_hint.clone();
        let stop = self.stop.clone();
        let worker_tx = loop_tx.clone();

        let thread = thread::Builder::new()
            .name("kvm-wayland-capture".into())
            .spawn(move || {
                run_wayland_capture(
                    displays,
                    permission_ok,
                    permission_hint,
                    events,
                    worker_tx,
                    loop_rx,
                    stop,
                );
            })
            .map_err(|e| format!("spawn wayland capture thread: {e}"))?;

        self.loop_tx = Some(loop_tx);
        self.threads.push(thread);
        Ok(())
    }

    fn set_barriers(&mut self, barriers: Vec<EdgeSegment>) -> Result<(), String> {
        if let Some(tx) = &self.loop_tx {
            let _ = tx.send(CapLoopMsg::Cmd(WaylandCapCmd::SetBarriers(barriers)));
        }
        Ok(())
    }

    fn begin_capture(&mut self) -> Result<(), String> {
        // Wayland InputCapture v1/v2 only activates via compositor pointer barriers.
        // Returning an error prevents HubRouter from entering an uncaptured remote state.
        Err("Wayland InputCapture only activates via screen-edge crossing".into())
    }

    fn release_capture(
        &mut self,
        warp_x: i32,
        warp_y: i32,
        capture_id: Option<u64>,
    ) -> Result<(), String> {
        if let Some(tx) = &self.loop_tx {
            let _ = tx.send(CapLoopMsg::Cmd(WaylandCapCmd::ReleaseCapture {
                warp_x,
                warp_y,
                capture_id,
            }));
        }
        Ok(())
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.inhibitor.set_active(active);
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(tx) = self.loop_tx.take() {
            let _ = tx.send(CapLoopMsg::Cmd(WaylandCapCmd::Stop));
        }
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        self.inhibitor.set_active(false);
    }
}

fn extract_u32(v: &OwnedValue) -> Option<u32> {
    u32::try_from(v)
        .ok()
        .or_else(|| i32::try_from(v).ok().and_then(|n| u32::try_from(n).ok()))
        .or_else(|| u64::try_from(v).ok().and_then(|n| u32::try_from(n).ok()))
}

fn extract_cursor_pos(v: &OwnedValue) -> Option<(f64, f64)> {
    if let Ok(pair) = <(f64, f64)>::try_from(v.clone()) {
        return Some(pair);
    }
    if let Value::Structure(s) = &**v {
        let fields = s.fields();
        if fields.len() >= 2 {
            let x = f64::try_from(&fields[0])
                .ok()
                .or_else(|| i32::try_from(&fields[0]).ok().map(f64::from))?;
            let y = f64::try_from(&fields[1])
                .ok()
                .or_else(|| i32::try_from(&fields[1]).ok().map(f64::from))?;
            return Some((x, y));
        }
    }
    None
}

fn infer_edge_from_barriers(barriers: &[EdgeSegment], cursor: (f64, f64)) -> Option<Edge> {
    if barriers.is_empty() {
        return None;
    }
    let first = barriers[0].edge;
    if barriers.iter().all(|b| b.edge == first) {
        return Some(first);
    }
    let (cx, cy) = cursor;
    barriers
        .iter()
        .min_by(|a, b| {
            let da = barrier_distance_sq(a, cx, cy);
            let db = barrier_distance_sq(b, cx, cy);
            da.total_cmp(&db)
        })
        .map(|b| b.edge)
}

fn barrier_distance_sq(seg: &EdgeSegment, x: f64, y: f64) -> f64 {
    let min_x = f64::from(seg.x1.min(seg.x2));
    let max_x = f64::from(seg.x1.max(seg.x2));
    let min_y = f64::from(seg.y1.min(seg.y2));
    let max_y = f64::from(seg.y1.max(seg.y2));
    let dx = if x < min_x {
        min_x - x
    } else if x > max_x {
        x - max_x
    } else {
        0.0
    };
    let dy = if y < min_y {
        min_y - y
    } else if y > max_y {
        y - max_y
    } else {
        0.0
    };
    dx * dx + dy * dy
}

const CAPTURE_TOKEN_FILE: &str = "kvm-wayland-capture.token";

fn close_portal_session(conn: &Connection, session_handle: &OwnedObjectPath) {
    if let Ok(sess) = Proxy::new(
        conn,
        PORTAL_DEST,
        session_handle.as_str(),
        "org.freedesktop.portal.Session",
    ) {
        let _ = sess.call::<_, _, ()>("Close", &());
    }
}

fn open_input_capture_session(
    conn: &Connection,
    proxy: &Proxy<'_>,
) -> Result<OwnedObjectPath, String> {
    // Prefer InputCapture v2 (`CreateSession2` + `Start` with `persist_mode = 2`
    // and `restore_token`) so compositors like KDE Plasma 6 persist approval
    // across restarts; fall back cleanly to v1 `CreateSession`.
    let session_token = next_token("ic_sess");
    let mut c2_opts: HashMap<&str, Value<'_>> = HashMap::new();
    c2_opts.insert("session_handle_token", Value::from(session_token.as_str()));
    if let Ok(c2_res) =
        proxy.call::<_, _, HashMap<String, OwnedValue>>("CreateSession2", &(c2_opts,))
        && let Some(session_handle) = c2_res
            .get("session_handle")
            .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
            .or_else(|| {
                c2_res
                    .get("session_handle")
                    .and_then(|v| String::try_from(v.clone()).ok())
                    .and_then(|s| OwnedObjectPath::try_from(s).ok())
            })
    {
        let saved_token = load_restore_token(CAPTURE_TOKEN_FILE);
        let start_tok = next_token("ic_start");
        let start_res = portal_request(conn, &start_tok, || {
            let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
            opts.insert("handle_token", Value::from(start_tok.as_str()));
            opts.insert("capabilities", Value::from(3u32));
            opts.insert("persist_mode", Value::from(2u32));
            if let Some(ref t) = saved_token {
                opts.insert("restore_token", Value::from(t.as_str()));
            }
            proxy
                .call::<_, _, OwnedObjectPath>("Start", &(&session_handle, "", opts))
                .map_err(|e| format!("InputCapture.Start: {e}"))
        });
        match start_res {
            Ok(res) => {
                if let Some(new_token) = res
                    .get("restore_token")
                    .and_then(|v| String::try_from(v.clone()).ok())
                {
                    save_restore_token(CAPTURE_TOKEN_FILE, &new_token);
                }
                return Ok(session_handle);
            }
            Err(err) => {
                close_portal_session(conn, &session_handle);
                return Err(err);
            }
        }
    }

    // Fallback: InputCapture v1 `CreateSession`.
    let handle_token = next_token("ic_create");
    let session_token = next_token("ic_sess");
    let results = portal_request(conn, &handle_token, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(handle_token.as_str()));
        opts.insert("session_handle_token", Value::from(session_token.as_str()));
        opts.insert("capabilities", Value::from(3u32));
        proxy
            .call::<_, _, OwnedObjectPath>("CreateSession", &("", opts))
            .map_err(|e| format!("InputCapture.CreateSession: {e}"))
    })?;
    results
        .get("session_handle")
        .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
        .or_else(|| {
            results
                .get("session_handle")
                .and_then(|v| String::try_from(v.clone()).ok())
                .and_then(|s| OwnedObjectPath::try_from(s).ok())
        })
        .ok_or_else(|| "InputCapture.CreateSession did not return session_handle".to_owned())
}

enum CaptureSessionOutcome {
    Stopped,
    Reconnect(String),
}

fn run_wayland_capture(
    displays_shared: Arc<Mutex<Vec<DisplayRect>>>,
    permission_ok: Arc<AtomicBool>,
    permission_hint: Arc<Mutex<Option<String>>>,
    events: Sender<CaptureEvent>,
    loop_tx: Sender<CapLoopMsg>,
    loop_rx: Receiver<CapLoopMsg>,
    stop: Arc<AtomicBool>,
) {
    let mut current_barriers: Vec<EdgeSegment> = Vec::new();
    let mut next_capture_id: u64 = 1;
    let mut session_gen: u64 = 0;
    let mut backoff = Duration::from_secs(1);

    while !stop.load(Ordering::Acquire) {
        session_gen = session_gen.wrapping_add(1);
        let started_at = Instant::now();
        match run_wayland_capture_session(
            session_gen,
            &displays_shared,
            &permission_ok,
            &permission_hint,
            &events,
            &loop_tx,
            &loop_rx,
            &stop,
            &mut current_barriers,
            &mut next_capture_id,
        ) {
            Ok(CaptureSessionOutcome::Stopped) => break,
            Ok(CaptureSessionOutcome::Reconnect(reason)) => {
                if started_at.elapsed() >= Duration::from_secs(10) {
                    backoff = Duration::from_secs(1);
                }
                permission_ok.store(false, Ordering::Release);
                *permission_hint.lock().unwrap() = Some(reason.clone());
                let _ = events.send(CaptureEvent::CaptureCancelled { capture_id: None });
                if !wait_or_drain_barriers(&loop_rx, &stop, &mut current_barriers, backoff) {
                    break;
                }
                backoff = (backoff * 2).min(Duration::from_secs(10));
            }
            Err(err) => {
                if started_at.elapsed() >= Duration::from_secs(10) {
                    backoff = Duration::from_secs(1);
                }
                permission_ok.store(false, Ordering::Release);
                *permission_hint.lock().unwrap() = Some(err.clone());
                let _ = events.send(CaptureEvent::BackendError(err.clone()));
                // Stop retrying immediately if the user explicitly cancelled authorization.
                if err.contains("cancelled by user") {
                    break;
                }
                if !wait_or_drain_barriers(&loop_rx, &stop, &mut current_barriers, backoff) {
                    break;
                }
                backoff = (backoff * 2).min(Duration::from_secs(10));
            }
        }
    }
}

/// Wait up to `delay` before reconnecting while still applying `SetBarriers`
/// updates and waking immediately on `Stop`. Returns `false` if stopped.
fn wait_or_drain_barriers(
    loop_rx: &Receiver<CapLoopMsg>,
    stop: &AtomicBool,
    current_barriers: &mut Vec<EdgeSegment>,
    delay: Duration,
) -> bool {
    let deadline = Instant::now() + delay;
    while !stop.load(Ordering::Acquire) {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return true;
        };
        match loop_rx.recv_timeout(remaining) {
            Ok(CapLoopMsg::Cmd(WaylandCapCmd::Stop))
            | Err(mpsc::RecvTimeoutError::Disconnected) => {
                stop.store(true, Ordering::Release);
                return false;
            }
            Ok(CapLoopMsg::Cmd(WaylandCapCmd::SetBarriers(b))) => {
                *current_barriers = b;
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => return true,
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn run_wayland_capture_session(
    session_gen: u64,
    displays_shared: &Arc<Mutex<Vec<DisplayRect>>>,
    permission_ok: &Arc<AtomicBool>,
    permission_hint: &Arc<Mutex<Option<String>>>,
    events: &Sender<CaptureEvent>,
    loop_tx: &Sender<CapLoopMsg>,
    loop_rx: &Receiver<CapLoopMsg>,
    stop: &Arc<AtomicBool>,
    current_barriers: &mut Vec<EdgeSegment>,
    next_capture_id: &mut u64,
) -> Result<CaptureSessionOutcome, String> {
    let conn = Connection::session().map_err(|e| format!("D-Bus session connect: {e}"))?;
    let proxy = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, INPUT_CAPTURE_IFACE)
        .map_err(|e| format!("InputCapture proxy: {e}"))?;

    // 1. Open InputCapture session (v2 CreateSession2+Start with restore_token,
    //    or v1 CreateSession fallback).
    let session_handle = open_input_capture_session(&conn, &proxy)?;

    // 2. GetZones
    let fetch_zones =
        |conn: &Connection, proxy: &Proxy<'_>| -> Result<(u32, Vec<DisplayRect>), String> {
            let tok = next_token("ic_zones");
            let res = portal_request(conn, &tok, || {
                let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                opts.insert("handle_token", Value::from(tok.as_str()));
                proxy
                    .call::<_, _, OwnedObjectPath>("GetZones", &(&session_handle, opts))
                    .map_err(|e| format!("InputCapture.GetZones: {e}"))
            })?;
            Ok(parse_zones(&res))
        };

    let (mut zone_set, initial_displays) = fetch_zones(&conn, &proxy)?;
    *displays_shared.lock().unwrap() = initial_displays.clone();
    let _ = events.send(CaptureEvent::DisplaysChanged(initial_displays));

    // 3. ConnectToEIS -> spawn EIS receiver thread
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let eis_fd: zbus::zvariant::OwnedFd = proxy
        .call("ConnectToEIS", &(&session_handle, empty_opts))
        .map_err(|e| format!("InputCapture.ConnectToEIS: {e}"))?;
    let std_fd: OwnedFd = eis_fd.into();
    let eis_stream = UnixStream::from(std_fd);
    let eis_ctx = ei::Context::new(eis_stream).map_err(|e| format!("EIS context: {e}"))?;
    let handshake = ei_handshake_blocking(
        &eis_ctx,
        "sean-toolbox",
        ei::handshake::ContextType::Receiver,
    )
    .map_err(|e| format!("EIS receiver handshake: {e}"))?;

    let session_stop = Arc::new(AtomicBool::new(false));
    let eis_stop = session_stop.clone();
    let eis_events = events.clone();
    let eis_loop_tx = loop_tx.clone();
    let eis_ready = Arc::new(AtomicBool::new(false));
    let eis_ready_rx = eis_ready.clone();
    let eis_perm_ok = permission_ok.clone();
    let eis_perm_hint = permission_hint.clone();
    *eis_perm_hint.lock().unwrap() = Some("等待 Wayland EIS 输入设备就绪".into());
    let eis_thread = thread::Builder::new()
        .name("kvm-wayland-eis-rx".into())
        .spawn(move || {
            eis_receiver_loop(
                session_gen,
                eis_ctx,
                handshake,
                eis_events,
                eis_loop_tx,
                eis_ready_rx,
                eis_perm_ok,
                eis_perm_hint,
                eis_stop,
            );
        })
        .map_err(|e| format!("spawn EIS receiver thread: {e}"))?;

    // 4. Subscribe to InputCapture signals (Activated / Deactivated / Disabled / ZonesChanged)
    //    on the SAME D-Bus connection (`conn.clone()`) so unicast portal signals
    //    addressed to our unique bus name are delivered.
    let sig_rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(INPUT_CAPTURE_IFACE)
        .map_err(|e| e.to_string())?
        .path(PORTAL_PATH)
        .map_err(|e| e.to_string())?
        .build();
    let sig_conn = conn.clone();
    let sig_iter = MessageIterator::for_match_rule(sig_rule, &sig_conn, Some(32))
        .map_err(|e| format!("subscribe InputCapture signals: {e}"))?;

    let sig_tx = loop_tx.clone();
    let sig_stop = session_stop.clone();
    let expected_session = session_handle.clone();
    let sig_thread = thread::Builder::new()
        .name("kvm-wayland-portal-sig".into())
        .spawn(move || {
            for msg in sig_iter {
                if sig_stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(msg) = msg else { continue };
                let member = msg
                    .header()
                    .member()
                    .map(|m| m.as_str().to_owned())
                    .unwrap_or_default();
                let Ok((sess, opts)) = msg
                    .body()
                    .deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>()
                else {
                    continue;
                };
                if sess != expected_session {
                    continue;
                }
                let signal = match member.as_str() {
                    "Activated" => {
                        let activation_id =
                            opts.get("activation_id").and_then(extract_u32).unwrap_or(0);
                        let barrier_id = opts
                            .get("barrier_id")
                            .or_else(|| opts.get("barrier"))
                            .and_then(extract_u32)
                            .unwrap_or(0);
                        let cursor = opts
                            .get("cursor_position")
                            .and_then(extract_cursor_pos)
                            .unwrap_or((0.0, 0.0));
                        PortalSignal::Activated {
                            activation_id,
                            barrier_id,
                            cursor,
                        }
                    }
                    "Deactivated" => {
                        let activation_id = opts.get("activation_id").and_then(extract_u32);
                        PortalSignal::Deactivated { activation_id }
                    }
                    "Disabled" => PortalSignal::Disabled,
                    "ZonesChanged" => PortalSignal::ZonesChanged,
                    _ => continue,
                };
                if sig_tx.send(CapLoopMsg::Sig(session_gen, signal)).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| format!("spawn portal signal thread: {e}"))?;

    // 5. Blocking event loop (0ms wake-up latency, monotonic capture_id correlation).
    let mut barrier_id_to_edge: HashMap<u32, Edge> = HashMap::new();
    // Active capture tracked as `(backend_capture_id, portal_activation_id)`.
    let mut active_capture: Option<(u64, u32)> = None;
    let mut portal_enabled = false;
    let mut armed_signature: Option<(u32, Vec<EdgeSegment>)> = None;
    let mut pending_barriers_dirty = false;

    let arm_barriers = |conn: &Connection,
                        proxy: &Proxy<'_>,
                        zone_set: u32,
                        barriers: &[EdgeSegment],
                        id_map: &mut HashMap<u32, Edge>,
                        portal_enabled: &mut bool,
                        armed_signature: &mut Option<(u32, Vec<EdgeSegment>)>|
     -> Result<(), String> {
        let want_enabled = !barriers.is_empty();
        if armed_signature
            .as_ref()
            .is_some_and(|(zs, bs)| *zs == zone_set && bs.as_slice() == barriers)
            && *portal_enabled == want_enabled
        {
            return Ok(());
        }
        id_map.clear();
        let mut list: Vec<HashMap<&str, Value<'_>>> = Vec::with_capacity(barriers.len());
        for (idx, seg) in barriers.iter().enumerate() {
            let bid = (idx as u32) + 1;
            id_map.insert(bid, seg.edge);
            // XDG InputCapture spec: pointer barriers sit on the top (horizontal)
            // or left (vertical) edge of their pixels and span endpoints INCLUSIVELY
            // (so [x1, x2] covers x2 - x1 + 1 pixels). Convert half-open EdgeSegment
            // spans to inclusive endpoints.
            let (x1, y1, x2, y2) = if seg.edge.is_vertical_edge() {
                (seg.x1, seg.y1, seg.x2, (seg.y2 - 1).max(seg.y1))
            } else {
                (seg.x1, seg.y1, (seg.x2 - 1).max(seg.x1), seg.y2)
            };
            let mut item: HashMap<&str, Value<'_>> = HashMap::new();
            item.insert("barrier_id", Value::from(bid));
            item.insert("position", Value::from((x1, y1, x2, y2)));
            list.push(item);
        }
        let tok = next_token("ic_barriers");
        let res = portal_request(conn, &tok, || {
            let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
            opts.insert("handle_token", Value::from(tok.as_str()));
            proxy
                .call::<_, _, OwnedObjectPath>(
                    "SetPointerBarriers",
                    &(&session_handle, opts, list, zone_set),
                )
                .map_err(|e| format!("InputCapture.SetPointerBarriers: {e}"))
        })?;
        if let Some(failed) = res
            .get("failed_barriers")
            .and_then(|v| Vec::<u32>::try_from(v.clone()).ok())
            && !failed.is_empty()
        {
            return Err(format!(
                "Wayland InputCapture rejected barrier ids: {failed:?}"
            ));
        }
        let empty: HashMap<&str, Value<'_>> = HashMap::new();
        if want_enabled {
            if !*portal_enabled {
                let _: () = proxy
                    .call("Enable", &(&session_handle, empty))
                    .map_err(|e| format!("InputCapture.Enable: {e}"))?;
                *portal_enabled = true;
            }
        } else if *portal_enabled {
            let _: () = proxy
                .call("Disable", &(&session_handle, empty))
                .map_err(|e| format!("InputCapture.Disable: {e}"))?;
            *portal_enabled = false;
        }
        *armed_signature = Some((zone_set, barriers.to_vec()));
        Ok(())
    };

    if !current_barriers.is_empty()
        && let Err(e) = arm_barriers(
            &conn,
            &proxy,
            zone_set,
            current_barriers,
            &mut barrier_id_to_edge,
            &mut portal_enabled,
            &mut armed_signature,
        )
    {
        let _ = events.send(CaptureEvent::BackendError(e));
    }

    let mut outcome = CaptureSessionOutcome::Stopped;
    while !stop.load(Ordering::Acquire) {
        let Ok(msg) = loop_rx.recv() else {
            break;
        };
        match msg {
            CapLoopMsg::Cmd(WaylandCapCmd::SetBarriers(barriers)) => {
                *current_barriers = barriers;
                if active_capture.is_some() && !current_barriers.is_empty() {
                    // Defer re-arming while an input capture is live so KWin
                    // does not interrupt the active remote session.
                    pending_barriers_dirty = true;
                } else {
                    pending_barriers_dirty = false;
                    if let Err(e) = arm_barriers(
                        &conn,
                        &proxy,
                        zone_set,
                        current_barriers,
                        &mut barrier_id_to_edge,
                        &mut portal_enabled,
                        &mut armed_signature,
                    ) {
                        let _ = events.send(CaptureEvent::BackendError(e));
                    }
                }
            }
            CapLoopMsg::Cmd(WaylandCapCmd::ReleaseCapture {
                warp_x,
                warp_y,
                capture_id,
            }) => {
                if let Some((cur_cid, act_id)) = active_capture
                    && capture_id.is_none_or(|expected| expected == cur_cid)
                {
                    active_capture = None;
                    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                    opts.insert("activation_id", Value::from(act_id));
                    opts.insert(
                        "cursor_position",
                        Value::from((f64::from(warp_x), f64::from(warp_y))),
                    );
                    let _ = proxy.call::<_, _, ()>("Release", &(&session_handle, opts));
                    if pending_barriers_dirty {
                        pending_barriers_dirty = false;
                        if let Err(e) = arm_barriers(
                            &conn,
                            &proxy,
                            zone_set,
                            current_barriers,
                            &mut barrier_id_to_edge,
                            &mut portal_enabled,
                            &mut armed_signature,
                        ) {
                            let _ = events.send(CaptureEvent::BackendError(e));
                        }
                    }
                }
            }
            CapLoopMsg::Cmd(WaylandCapCmd::Stop) => {
                stop.store(true, Ordering::Release);
                outcome = CaptureSessionOutcome::Stopped;
                break;
            }
            CapLoopMsg::Sig(msg_gen, _) | CapLoopMsg::EisDisconnected(msg_gen, _)
                if msg_gen != session_gen =>
            {
                // Ignore leftover signals from a previously closed portal session.
            }
            CapLoopMsg::Sig(
                _,
                PortalSignal::Activated {
                    activation_id,
                    barrier_id,
                    cursor,
                },
            ) => {
                // Safety guardrail: never hold compositor input capture unless
                // the EIS receiver has bound at least one input device.
                if !eis_ready.load(Ordering::Acquire) {
                    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                    opts.insert("activation_id", Value::from(activation_id));
                    opts.insert("cursor_position", Value::from(cursor));
                    let _ = proxy.call::<_, _, ()>("Release", &(&session_handle, opts));
                    let _ = events.send(CaptureEvent::BackendError(
                        "Wayland EIS 输入设备未就绪，已自动释放捕获以防止本机鼠键锁定".into(),
                    ));
                    continue;
                }
                let edge = barrier_id_to_edge
                    .get(&barrier_id)
                    .copied()
                    .or_else(|| infer_edge_from_barriers(current_barriers, cursor));
                if let Some(edge) = edge {
                    let cid = *next_capture_id;
                    *next_capture_id = next_capture_id.wrapping_add(1).max(1);
                    active_capture = Some((cid, activation_id));
                    let displays = displays_shared.lock().unwrap().clone();
                    let norm = position_to_norm_q16(
                        &displays,
                        edge,
                        None,
                        cursor.0.round() as i32,
                        cursor.1.round() as i32,
                    );
                    let _ = events.send(CaptureEvent::EdgeCrossed {
                        capture_id: cid,
                        edge,
                        norm_pos_q16: norm,
                        lock_state: 0,
                    });
                } else {
                    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                    opts.insert("activation_id", Value::from(activation_id));
                    opts.insert("cursor_position", Value::from(cursor));
                    let _ = proxy.call::<_, _, ()>("Release", &(&session_handle, opts));
                    let _ = events.send(CaptureEvent::CaptureCancelled { capture_id: None });
                }
            }
            CapLoopMsg::Sig(_, PortalSignal::Deactivated { activation_id }) => {
                if let Some((cur_cid, cur_act)) = active_capture
                    && activation_id.is_none_or(|id| id == cur_act)
                {
                    active_capture = None;
                    let _ = events.send(CaptureEvent::CaptureCancelled {
                        capture_id: Some(cur_cid),
                    });
                    if pending_barriers_dirty {
                        pending_barriers_dirty = false;
                        if let Err(e) = arm_barriers(
                            &conn,
                            &proxy,
                            zone_set,
                            current_barriers,
                            &mut barrier_id_to_edge,
                            &mut portal_enabled,
                            &mut armed_signature,
                        ) {
                            let _ = events.send(CaptureEvent::BackendError(e));
                        }
                    }
                }
            }
            CapLoopMsg::Sig(_, PortalSignal::Disabled) => {
                let prev_cid = active_capture.take().map(|(cid, _)| cid);
                portal_enabled = false;
                armed_signature = None;
                pending_barriers_dirty = false;
                let _ = events.send(CaptureEvent::CaptureCancelled {
                    capture_id: prev_cid,
                });
                if !current_barriers.is_empty() {
                    let _ = arm_barriers(
                        &conn,
                        &proxy,
                        zone_set,
                        current_barriers,
                        &mut barrier_id_to_edge,
                        &mut portal_enabled,
                        &mut armed_signature,
                    );
                }
            }
            CapLoopMsg::Sig(_, PortalSignal::ZonesChanged) => {
                if let Ok((new_set, new_displays)) = fetch_zones(&conn, &proxy) {
                    zone_set = new_set;
                    armed_signature = None;
                    *displays_shared.lock().unwrap() = new_displays.clone();
                    // Let HubWorker recompute fresh EdgeSegments for the new layout
                    // and send `SetBarriers` instead of re-arming stale coordinates.
                    let _ = events.send(CaptureEvent::DisplaysChanged(new_displays));
                }
            }
            CapLoopMsg::EisDisconnected(_, reason) => {
                let prev_cid = active_capture.take().map(|(cid, _)| cid);
                let _ = events.send(CaptureEvent::CaptureCancelled {
                    capture_id: prev_cid,
                });
                outcome = CaptureSessionOutcome::Reconnect(reason);
                break;
            }
        }
    }

    session_stop.store(true, Ordering::Release);
    let empty: HashMap<&str, Value<'_>> = HashMap::new();
    let _ = proxy.call::<_, _, ()>("Disable", &(&session_handle, empty));
    close_portal_session(&conn, &session_handle);
    let _ = eis_thread.join();
    // Detach `sig_thread`: `sig_iter` exits when `sig_conn` disconnects or the
    // next signal arrives; do not block shutdown waiting for an idle D-Bus signal.
    drop(sig_thread);
    drop(sig_conn);
    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
fn eis_receiver_loop(
    session_gen: u64,
    context: ei::Context,
    handshake: reis::handshake::HandshakeResp,
    events: Sender<CaptureEvent>,
    loop_tx: Sender<CapLoopMsg>,
    eis_ready: Arc<AtomicBool>,
    permission_ok: Arc<AtomicBool>,
    permission_hint: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
) {
    let mut converter = EiEventConverter::new(&context, handshake);
    let fd = context.as_raw_fd();
    let mut scroll_acc_x = 0.0f64;
    let mut scroll_acc_y = 0.0f64;
    let mut active_devices: usize = 0;
    let mut disconnect_reason: Option<String> = None;

    while !stop.load(Ordering::Acquire) {
        // IMPORTANT: Always drain already-buffered events BEFORE polling the fd.
        // `ei_handshake_blocking` reads the initial `ei_connection.seat` burst
        // into `context`'s buffer alongside `ei_handshake.connection`; polling
        // first would starve `SeatAdded` forever and leave EIS unbound.
        let mut drained_any = false;
        let mut batch_dx = 0.0f64;
        let mut batch_dy = 0.0f64;
        let mut frame_disc_dx: i32 = 0;
        let mut frame_disc_dy: i32 = 0;
        let mut frame_delta_dx: f64 = 0.0;
        let mut frame_delta_dy: f64 = 0.0;
        let flush_batch_motion = |dx: &mut f64, dy: &mut f64| {
            if *dx != 0.0 || *dy != 0.0 {
                let _ = events.send(CaptureEvent::PointerMotionRel {
                    dx_fp16: f64_to_fp16(*dx),
                    dy_fp16: f64_to_fp16(*dy),
                });
                *dx = 0.0;
                *dy = 0.0;
            }
        };
        // Deduplicate per-frame scroll events: compositors such as KWin may emit
        // both `ScrollDiscrete` (v120 detents) and `ScrollDelta` (pixels) in the
        // same `ei_device.frame` for a mouse wheel notch. Prefer exact discrete
        // detents when present; otherwise accumulate smooth touchpad deltas.
        let flush_frame_scroll = |disc_dx: &mut i32,
                                  disc_dy: &mut i32,
                                  delta_dx: &mut f64,
                                  delta_dy: &mut f64,
                                  acc_x: &mut f64,
                                  acc_y: &mut f64| {
            if *disc_dx != 0 || *disc_dy != 0 {
                // Wayland/libei positive dy = scroll down; normalize to protocol
                // convention (positive dy_v120 = scroll up, positive dx_v120 = right).
                let _ = events.send(CaptureEvent::PointerScroll {
                    dx_v120: *disc_dx,
                    dy_v120: -*disc_dy,
                });
                *disc_dx = 0;
                *disc_dy = 0;
                *delta_dx = 0.0;
                *delta_dy = 0.0;
                *acc_x = 0.0;
                *acc_y = 0.0;
            } else if *delta_dx != 0.0 || *delta_dy != 0.0 {
                *acc_x += *delta_dx * 8.0;
                *acc_y += -*delta_dy * 8.0;
                *delta_dx = 0.0;
                *delta_dy = 0.0;
                let dx = acc_x.trunc() as i32;
                let dy = acc_y.trunc() as i32;
                if dx != 0 || dy != 0 {
                    *acc_x -= f64::from(dx);
                    *acc_y -= f64::from(dy);
                    let _ = events.send(CaptureEvent::PointerScroll {
                        dx_v120: dx,
                        dy_v120: dy,
                    });
                }
            }
        };
        while let Some(res) = context.pending_event() {
            drained_any = true;
            let Ok(ev) = (match res {
                PendingRequestResult::Request(ev) => Ok(ev),
                PendingRequestResult::ParseError(_) | PendingRequestResult::InvalidObject(_) => {
                    Err(())
                }
            }) else {
                continue;
            };
            if converter.handle_event(ev).is_err() {
                continue;
            }
            while let Some(high) = converter.next_event() {
                match high {
                    EiEvent::SeatAdded(s) => {
                        let caps = DeviceCapability::Pointer
                            | DeviceCapability::Button
                            | DeviceCapability::Scroll
                            | DeviceCapability::Keyboard;
                        s.seat.bind_capabilities(caps);
                        let _ = context.flush();
                    }
                    EiEvent::DeviceAdded(_) => {
                        active_devices += 1;
                        eis_ready.store(true, Ordering::Release);
                        permission_ok.store(true, Ordering::Release);
                        *permission_hint.lock().unwrap() = None;
                    }
                    EiEvent::DeviceRemoved(_) => {
                        active_devices = active_devices.saturating_sub(1);
                        if active_devices == 0 {
                            eis_ready.store(false, Ordering::Release);
                        }
                    }
                    EiEvent::PointerMotion(m) => {
                        batch_dx += f64::from(m.dx);
                        batch_dy += f64::from(m.dy);
                    }
                    EiEvent::Button(b) => {
                        flush_batch_motion(&mut batch_dx, &mut batch_dy);
                        flush_frame_scroll(
                            &mut frame_disc_dx,
                            &mut frame_disc_dy,
                            &mut frame_delta_dx,
                            &mut frame_delta_dy,
                            &mut scroll_acc_x,
                            &mut scroll_acc_y,
                        );
                        if let Some(btn) = evdev_button_to_mouse(b.button) {
                            let _ = events.send(CaptureEvent::PointerButton {
                                button: btn,
                                pressed: b.state == ei::button::ButtonState::Press,
                            });
                        }
                    }
                    EiEvent::ScrollDiscrete(s) => {
                        flush_batch_motion(&mut batch_dx, &mut batch_dy);
                        frame_disc_dx = frame_disc_dx.saturating_add(s.discrete_dx);
                        frame_disc_dy = frame_disc_dy.saturating_add(s.discrete_dy);
                    }
                    EiEvent::ScrollDelta(s) => {
                        flush_batch_motion(&mut batch_dx, &mut batch_dy);
                        frame_delta_dx += f64::from(s.dx);
                        frame_delta_dy += f64::from(s.dy);
                    }
                    EiEvent::ScrollStop(_) | EiEvent::ScrollCancel(_) => {
                        flush_frame_scroll(
                            &mut frame_disc_dx,
                            &mut frame_disc_dy,
                            &mut frame_delta_dx,
                            &mut frame_delta_dy,
                            &mut scroll_acc_x,
                            &mut scroll_acc_y,
                        );
                        scroll_acc_x = 0.0;
                        scroll_acc_y = 0.0;
                    }
                    EiEvent::Frame(_) => {
                        flush_batch_motion(&mut batch_dx, &mut batch_dy);
                        flush_frame_scroll(
                            &mut frame_disc_dx,
                            &mut frame_disc_dy,
                            &mut frame_delta_dx,
                            &mut frame_delta_dy,
                            &mut scroll_acc_x,
                            &mut scroll_acc_y,
                        );
                    }
                    EiEvent::KeyboardKey(k) => {
                        flush_batch_motion(&mut batch_dx, &mut batch_dy);
                        flush_frame_scroll(
                            &mut frame_disc_dx,
                            &mut frame_disc_dy,
                            &mut frame_delta_dx,
                            &mut frame_delta_dy,
                            &mut scroll_acc_x,
                            &mut scroll_acc_y,
                        );
                        if let Some((page, usage)) = evdev_to_hid(k.key) {
                            let _ = events.send(CaptureEvent::KeyEvent {
                                usage_page: page,
                                usage,
                                pressed: k.state == ei::keyboard::KeyState::Press,
                            });
                        }
                    }
                    EiEvent::Disconnected(_) => {
                        flush_batch_motion(&mut batch_dx, &mut batch_dy);
                        flush_frame_scroll(
                            &mut frame_disc_dx,
                            &mut frame_disc_dy,
                            &mut frame_delta_dx,
                            &mut frame_delta_dy,
                            &mut scroll_acc_x,
                            &mut scroll_acc_y,
                        );
                        disconnect_reason = Some("Wayland EIS 连接已断开，正在重连".into());
                        break;
                    }
                    _ => {}
                }
            }
            if disconnect_reason.is_some() {
                break;
            }
        }
        flush_batch_motion(&mut batch_dx, &mut batch_dy);
        flush_frame_scroll(
            &mut frame_disc_dx,
            &mut frame_disc_dy,
            &mut frame_delta_dx,
            &mut frame_delta_dy,
            &mut scroll_acc_x,
            &mut scroll_acc_y,
        );
        if disconnect_reason.is_some() {
            break;
        }
        if drained_any {
            continue;
        }
        if !poll_fd_readable(fd, 50) {
            continue;
        }
        match context.read() {
            Ok(0) => {
                disconnect_reason = Some("Wayland EIS 通道关闭，正在重连".into());
                break;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => {
                disconnect_reason = Some(format!("Wayland EIS 读取错误 ({e})，正在重连"));
                break;
            }
        }
    }

    eis_ready.store(false, Ordering::Release);
    if !stop.load(Ordering::Acquire) {
        permission_ok.store(false, Ordering::Release);
        let reason = disconnect_reason.unwrap_or_else(|| "Wayland EIS 会话中断，正在重连".into());
        let _ = loop_tx.send(CapLoopMsg::EisDisconnected(session_gen, reason));
    }
}

// ---------------------------------------------------------------------------
// Wayland Emulate Backend (Client via RemoteDesktop Portal + EIS Sender)

const REMOTE_TOKEN_FILE: &str = "kvm-wayland-remote.token";

struct EisSenderDevices {
    context: ei::Context,
    connection: reis::event::Connection,
    pointer_abs: Option<(Device, ei::PointerAbsolute)>,
    pointer_rel: Option<(Device, ei::Pointer)>,
    button_dev: Option<(Device, ei::Button)>,
    scroll_dev: Option<(Device, ei::Scroll)>,
    keyboard_dev: Option<(Device, ei::Keyboard)>,
    emulating: bool,
    seq: u32,
}

impl EisSenderDevices {
    fn start_emulating_all(&mut self) {
        if self.emulating {
            return;
        }
        self.seq = self.seq.wrapping_add(1);
        let serial = self.connection.serial();
        for dev in self.unique_devices() {
            dev.device().start_emulating(serial, self.seq);
        }
        self.emulating = true;
        let _ = self.context.flush();
    }

    fn stop_emulating_all(&mut self) {
        if !self.emulating {
            return;
        }
        let serial = self.connection.serial();
        for dev in self.unique_devices() {
            dev.device().stop_emulating(serial);
        }
        self.emulating = false;
        let _ = self.context.flush();
    }

    fn unique_devices(&self) -> Vec<Device> {
        let mut out: Vec<Device> = Vec::new();
        for opt in [
            self.pointer_abs.as_ref().map(|(d, _)| d),
            self.pointer_rel.as_ref().map(|(d, _)| d),
            self.button_dev.as_ref().map(|(d, _)| d),
            self.scroll_dev.as_ref().map(|(d, _)| d),
            self.keyboard_dev.as_ref().map(|(d, _)| d),
        ]
        .into_iter()
        .flatten()
        {
            if !out.iter().any(|existing| existing == opt) {
                out.push(opt.clone());
            }
        }
        out
    }

    fn frame(&self, dev: &Device) {
        dev.device().frame(self.connection.serial(), monotonic_us());
        let _ = self.context.flush();
    }
}

pub struct WaylandEmulateBackend {
    displays: Arc<Mutex<Vec<DisplayRect>>>,
    permission_ok: Arc<AtomicBool>,
    permission_hint: Arc<Mutex<Option<String>>>,
    sender: Arc<Mutex<Option<EisSenderDevices>>>,
    events: Option<Sender<EmulateEvent>>,
    cursor_x: f64,
    cursor_y: f64,
    entry_guard: Option<(Edge, Instant)>,
    pressed_keys: HashSet<u32>,
    pressed_buttons: HashSet<u32>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    inhibitor: ScreenSaverInhibitor,
}

impl WaylandEmulateBackend {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            displays: Arc::new(Mutex::new(vec![DisplayRect {
                name: "wayland-0".into(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                scale_pct: 100,
                primary: true,
            }])),
            permission_ok: Arc::new(AtomicBool::new(false)),
            permission_hint: Arc::new(Mutex::new(Some(
                "等待 Wayland RemoteDesktop Portal 授权".into(),
            ))),
            sender: Arc::new(Mutex::new(None)),
            events: None,
            cursor_x: 100.0,
            cursor_y: 100.0,
            entry_guard: None,
            pressed_keys: HashSet::new(),
            pressed_buttons: HashSet::new(),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            inhibitor: ScreenSaverInhibitor::new(),
        })
    }

    fn bounds(&self) -> (i32, i32, i32, i32) {
        let displays = self.displays.lock().unwrap();
        let min_x = displays.iter().map(|d| d.x).min().unwrap_or(0);
        let min_y = displays.iter().map(|d| d.y).min().unwrap_or(0);
        let max_x = displays.iter().map(|d| d.right()).max().unwrap_or(1) - 1;
        let max_y = displays.iter().map(|d| d.bottom()).max().unwrap_or(1) - 1;
        (min_x, min_y, max_x.max(min_x), max_y.max(min_y))
    }
}

impl EmulateBackend for WaylandEmulateBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            backend_name: "linux-wayland-portal".into(),
            elevated_service: false,
            permission_ok: self.permission_ok.load(Ordering::Acquire),
            permission_hint: self.permission_hint.lock().unwrap().clone(),
        }
    }

    fn displays(&self) -> Vec<DisplayRect> {
        self.displays.lock().unwrap().clone()
    }

    fn start(&mut self, events: Sender<EmulateEvent>) -> Result<(), String> {
        self.events = Some(events.clone());
        let displays = self.displays.clone();
        let permission_ok = self.permission_ok.clone();
        let permission_hint = self.permission_hint.clone();
        let sender_slot = self.sender.clone();
        let stop = self.stop.clone();

        let handle = thread::Builder::new()
            .name("kvm-wayland-emulate".into())
            .spawn(move || {
                if let Err(err) = run_wayland_emulate(
                    displays,
                    permission_ok.clone(),
                    permission_hint.clone(),
                    sender_slot,
                    events.clone(),
                    stop,
                ) {
                    permission_ok.store(false, Ordering::Release);
                    *permission_hint.lock().unwrap() = Some(err.clone());
                    let _ = events.send(EmulateEvent::BackendError(err));
                }
            })
            .map_err(|e| format!("spawn wayland emulate thread: {e}"))?;
        self.thread = Some(handle);
        Ok(())
    }

    fn enter(
        &mut self,
        entry_edge: Edge,
        norm_pos_q16: u16,
        _lock_state: u8,
    ) -> Result<(), String> {
        let displays = self.displays.lock().unwrap().clone();
        let (x, y) = norm_q16_to_position(&displays, entry_edge, None, norm_pos_q16);
        self.cursor_x = f64::from(x);
        self.cursor_y = f64::from(y);
        self.entry_guard = Some((entry_edge, Instant::now()));
        if let Some(s) = self.sender.lock().unwrap().as_mut() {
            s.start_emulating_all();
            if let Some((dev, abs)) = &s.pointer_abs {
                abs.motion_absolute(x as f32, y as f32);
                s.frame(dev);
            }
        }
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        self.entry_guard = None;
        self.release_all()?;
        if let Some(s) = self.sender.lock().unwrap().as_mut() {
            s.stop_emulating_all();
        }
        Ok(())
    }

    fn motion_rel(&mut self, dx_fp16: i32, dy_fp16: i32) -> Result<(), String> {
        let dx = fp16_to_f64(dx_fp16);
        let dy = fp16_to_f64(dy_fp16);
        let nx = self.cursor_x + dx;
        let ny = self.cursor_y + dy;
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
        let displays = self.displays.lock().unwrap().clone();
        let (cx, cy) = clamp_to_displays(
            &displays,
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
                    &displays,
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

        if let Some(s) = self.sender.lock().unwrap().as_ref() {
            if let Some((dev, rel)) = &s.pointer_rel {
                rel.motion_relative(dx as f32, dy as f32);
                s.frame(dev);
            } else if let Some((dev, abs)) = &s.pointer_abs {
                abs.motion_absolute(self.cursor_x as f32, self.cursor_y as f32);
                s.frame(dev);
            }
        }
        Ok(())
    }

    fn button(&mut self, button: MouseButton, pressed: bool) -> Result<(), String> {
        let code = mouse_to_evdev_button(button);
        if pressed {
            self.pressed_buttons.insert(code);
        } else {
            self.pressed_buttons.remove(&code);
        }
        if let Some(s) = self.sender.lock().unwrap().as_ref()
            && let Some((dev, btn)) = &s.button_dev
        {
            let st = if pressed {
                ei::button::ButtonState::Press
            } else {
                ei::button::ButtonState::Released
            };
            btn.button(code, st);
            s.frame(dev);
        }
        Ok(())
    }

    fn scroll(&mut self, dx_v120: i32, dy_v120: i32) -> Result<(), String> {
        if let Some(s) = self.sender.lock().unwrap().as_ref()
            && let Some((dev, sc)) = &s.scroll_dev
        {
            sc.scroll_discrete(dx_v120, -dy_v120);
            s.frame(dev);
        }
        Ok(())
    }

    fn key(&mut self, usage_page: u8, usage: u16, pressed: bool) -> Result<(), String> {
        let Some(evdev) = hid_to_evdev(usage_page, usage) else {
            return Ok(());
        };
        if pressed {
            self.pressed_keys.insert(evdev);
        } else {
            self.pressed_keys.remove(&evdev);
        }
        if let Some(s) = self.sender.lock().unwrap().as_ref()
            && let Some((dev, kb)) = &s.keyboard_dev
        {
            let st = if pressed {
                ei::keyboard::KeyState::Press
            } else {
                ei::keyboard::KeyState::Released
            };
            kb.key(evdev, st);
            s.frame(dev);
        }
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), String> {
        if let Some(s) = self.sender.lock().unwrap().as_ref() {
            if let Some((dev, kb)) = &s.keyboard_dev {
                for key in self.pressed_keys.drain() {
                    kb.key(key, ei::keyboard::KeyState::Released);
                }
                s.frame(dev);
            } else {
                self.pressed_keys.clear();
            }
            if let Some((dev, btn)) = &s.button_dev {
                for code in self.pressed_buttons.drain() {
                    btn.button(code, ei::button::ButtonState::Released);
                }
                s.frame(dev);
            } else {
                self.pressed_buttons.clear();
            }
        } else {
            self.pressed_keys.clear();
            self.pressed_buttons.clear();
        }
        Ok(())
    }

    fn wake_display(&mut self) {
        if let Some(s) = self.sender.lock().unwrap().as_ref()
            && let Some((dev, rel)) = &s.pointer_rel
        {
            rel.motion_relative(0.0, 0.0);
            s.frame(dev);
        }
    }

    fn set_prevent_sleep(&mut self, active: bool) {
        self.inhibitor.set_active(active);
    }

    fn stop(&mut self) {
        let _ = self.release_all();
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.sender.lock().unwrap().take();
        self.inhibitor.set_active(false);
    }
}

fn run_wayland_emulate(
    displays_shared: Arc<Mutex<Vec<DisplayRect>>>,
    permission_ok: Arc<AtomicBool>,
    permission_hint: Arc<Mutex<Option<String>>>,
    sender_slot: Arc<Mutex<Option<EisSenderDevices>>>,
    events: Sender<EmulateEvent>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let conn = Connection::session().map_err(|e| format!("D-Bus session connect: {e}"))?;
    let proxy = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, REMOTE_DESKTOP_IFACE)
        .map_err(|e| format!("RemoteDesktop proxy: {e}"))?;

    // 1. CreateSession
    let tok = next_token("rd_create");
    let sess_tok = next_token("rd_sess");
    let results = portal_request(&conn, &tok, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok.as_str()));
        opts.insert("session_handle_token", Value::from(sess_tok.as_str()));
        proxy
            .call::<_, _, OwnedObjectPath>("CreateSession", &(opts,))
            .map_err(|e| format!("RemoteDesktop.CreateSession: {e}"))
    })?;
    let session_handle: OwnedObjectPath = results
        .get("session_handle")
        .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
        .or_else(|| {
            results
                .get("session_handle")
                .and_then(|v| String::try_from(v.clone()).ok())
                .and_then(|s| OwnedObjectPath::try_from(s).ok())
        })
        .ok_or_else(|| "RemoteDesktop.CreateSession did not return session_handle".to_owned())?;

    // 2. SelectDevices (types = 1 KEYBOARD | 2 POINTER = 3, persist_mode = 2)
    let saved_token = load_restore_token(REMOTE_TOKEN_FILE);
    let tok = next_token("rd_select");
    let _ = portal_request(&conn, &tok, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok.as_str()));
        opts.insert("types", Value::from(3u32));
        opts.insert("persist_mode", Value::from(2u32));
        if let Some(ref t) = saved_token {
            opts.insert("restore_token", Value::from(t.as_str()));
        }
        proxy
            .call::<_, _, OwnedObjectPath>("SelectDevices", &(&session_handle, opts))
            .map_err(|e| format!("RemoteDesktop.SelectDevices: {e}"))
    })?;

    // 3. Start (persists new restore_token if provided)
    let tok = next_token("rd_start");
    let start_res = portal_request(&conn, &tok, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok.as_str()));
        proxy
            .call::<_, _, OwnedObjectPath>("Start", &(&session_handle, "", opts))
            .map_err(|e| format!("RemoteDesktop.Start: {e}"))
    })?;
    if let Some(new_token) = start_res
        .get("restore_token")
        .and_then(|v| String::try_from(v.clone()).ok())
    {
        save_restore_token(REMOTE_TOKEN_FILE, &new_token);
    }

    // 4. ConnectToEIS
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let eis_fd: zbus::zvariant::OwnedFd = proxy
        .call("ConnectToEIS", &(&session_handle, empty_opts))
        .map_err(|e| format!("RemoteDesktop.ConnectToEIS: {e}"))?;
    let std_fd: OwnedFd = eis_fd.into();
    let eis_ctx =
        ei::Context::new(UnixStream::from(std_fd)).map_err(|e| format!("EIS context: {e}"))?;
    let handshake =
        ei_handshake_blocking(&eis_ctx, "sean-toolbox", ei::handshake::ContextType::Sender)
            .map_err(|e| format!("EIS sender handshake: {e}"))?;

    let mut converter = EiEventConverter::new(&eis_ctx, handshake);
    let ei_conn = converter.connection().clone();
    *sender_slot.lock().unwrap() = Some(EisSenderDevices {
        context: eis_ctx.clone(),
        connection: ei_conn,
        pointer_abs: None,
        pointer_rel: None,
        button_dev: None,
        scroll_dev: None,
        keyboard_dev: None,
        emulating: false,
        seq: 0,
    });

    permission_ok.store(true, Ordering::Release);
    *permission_hint.lock().unwrap() = None;

    let fd = eis_ctx.as_raw_fd();
    while !stop.load(Ordering::Acquire) {
        let mut drained_any = false;
        while let Some(res) = eis_ctx.pending_event() {
            drained_any = true;
            let PendingRequestResult::Request(ev) = res else {
                continue;
            };
            if converter.handle_event(ev).is_err() {
                continue;
            }
            let _ = eis_ctx.flush();
            while let Some(high) = converter.next_event() {
                match high {
                    EiEvent::SeatAdded(s) => {
                        let caps = DeviceCapability::Pointer
                            | DeviceCapability::PointerAbsolute
                            | DeviceCapability::Button
                            | DeviceCapability::Scroll
                            | DeviceCapability::Keyboard;
                        s.seat.bind_capabilities(caps);
                        let _ = eis_ctx.flush();
                    }
                    EiEvent::DeviceResumed(r) => {
                        if let Some(slot) = sender_slot.lock().unwrap().as_mut()
                            && slot.emulating
                        {
                            let serial = slot.connection.serial();
                            r.device.device().start_emulating(serial, slot.seq);
                            let _ = slot.context.flush();
                        }
                    }
                    EiEvent::DeviceAdded(d) => {
                        let dev = d.device;
                        if !dev.regions().is_empty() {
                            let mut rects = Vec::new();
                            for (i, r) in dev.regions().iter().enumerate() {
                                rects.push(DisplayRect {
                                    name: format!("wayland-region-{i}"),
                                    x: r.x as i32,
                                    y: r.y as i32,
                                    width: r.width,
                                    height: r.height,
                                    scale_pct: (r.scale * 100.0).round() as u16,
                                    primary: i == 0,
                                });
                            }
                            *displays_shared.lock().unwrap() = rects.clone();
                            let _ = events.send(EmulateEvent::DisplaysChanged(rects));
                        }
                        if let Some(slot) = sender_slot.lock().unwrap().as_mut() {
                            if let Some(p) = dev.interface::<ei::PointerAbsolute>() {
                                slot.pointer_abs = Some((dev.clone(), p));
                            }
                            if let Some(p) = dev.interface::<ei::Pointer>() {
                                slot.pointer_rel = Some((dev.clone(), p));
                            }
                            if let Some(b) = dev.interface::<ei::Button>() {
                                slot.button_dev = Some((dev.clone(), b));
                            }
                            if let Some(sc) = dev.interface::<ei::Scroll>() {
                                slot.scroll_dev = Some((dev.clone(), sc));
                            }
                            if let Some(kb) = dev.interface::<ei::Keyboard>() {
                                slot.keyboard_dev = Some((dev.clone(), kb));
                            }
                        }
                    }
                    EiEvent::Disconnected(_) => {
                        close_portal_session(&conn, &session_handle);
                        return Ok(());
                    }
                    _ => {}
                }
            }
        }
        if drained_any {
            continue;
        }
        if !poll_fd_readable(fd, 50) {
            continue;
        }
        match eis_ctx.read() {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(_) => break,
        }
    }
    close_portal_session(&conn, &session_handle);
    Ok(())
}

#[allow(dead_code)]
fn _unused_primary_center_check(displays: &[DisplayRect]) -> (i32, i32) {
    primary_display_center(displays)
}
