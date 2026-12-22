//! Noise-encrypted, low-latency TCP KVM service for both `Hub` and `Client`.
//!
//! Features:
//! - `TCP_NODELAY` on every connection, Noise NNpsk0 with shared `link.key`
//! - 5s `Ping`/`Pong` heartbeat with live RTT measurement & 15s silence timeout
//! - Bounded outbound queue that coalesces consecutive `PointerMotionRel`
//!   frames under backpressure so high-polling-rate mice never lag or drop
//!   total movement delta, while keys/clicks/Enter/Leave remain strictly ordered.

use crate::backend::{
    CaptureBackend, CaptureEvent, EmulateBackend, EmulateEvent, PlatformCapabilities,
    platform_capture_backend, platform_emulate_backend,
};
use crate::hid::{is_repeatable_hid, modifier_key_bit};
use crate::protocol::{KVM_PROTO_VERSION, KvmMessage};
use crate::state::{HubRouter, RouterAction};
use crate::topology::{SwitchGuard, outer_edge_segments};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{BufReader, ErrorKind},
    net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use toolbox_core::{LinkKvmConfig, LinkRole, LinkTopologyConfig};
use toolbox_link_net::{
    KEY_BYTES, Session, handshake_with_deadline, read_key, read_packet_buffered,
    read_packet_deadline, validate_device_id, write_packet_fast,
};

pub const KVM_HEARTBEAT: Duration = Duration::from_secs(2);
pub const KVM_SILENCE_TIMEOUT: Duration = Duration::from_secs(8);
pub const KVM_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const ACTIVE_PEER_LIVENESS_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_BACKOFF: Duration = Duration::from_secs(20);
const IDLE_POLL: Duration = Duration::from_millis(200);
const TICK: Duration = Duration::from_millis(500);
/// Minimum interval between outbound `PointerMotionRel` packets (~250Hz).
/// Guarantees every 120Hz/165Hz vsync frame gets fresh updates with zero beat
/// judder while still coalescing 1000–4000Hz gaming mice 4–16×; first motion
/// after idle and all non-motion events go out immediately (0ms delay).
const MOTION_PACING: Duration = Duration::from_millis(4);
const LEAVE_REQUEST_COOLDOWN: Duration = Duration::from_millis(250);
const MAX_PENDING_HANDSHAKES: usize = 8;
const MAX_OUTBOUND_QUEUE: usize = 512;

pub type PeerResolver = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct KvmSettings {
    pub role: LinkRole,
    pub listen_addr: String,
    pub hub_addr: String,
    pub key_path: PathBuf,
    pub device_id: String,
    pub device_name: String,
    pub kvm: LinkKvmConfig,
    pub topology: LinkTopologyConfig,
    pub peer_resolver: Option<PeerResolver>,
    pub silence_timeout: Duration,
}

impl std::fmt::Debug for KvmSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KvmSettings")
            .field("role", &self.role)
            .field("listen_addr", &self.listen_addr)
            .field("hub_addr", &self.hub_addr)
            .field("device_id", &self.device_id)
            .field("device_name", &self.device_name)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KvmPeerRuntime {
    pub device_id: String,
    pub device_name: String,
    pub os: String,
    pub rtt_ms: Option<u32>,
    pub elevated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KvmStatus {
    pub enabled: bool,
    pub backend: String,
    pub active_device: String,
    pub locked_to_screen: bool,
    pub elevated_service: bool,
    pub permission_ok: bool,
    pub permission_hint: Option<String>,
    pub peers: Vec<KvmPeerRuntime>,
    pub last_error: Option<String>,
    pub suspended: bool,
    pub suspended_by: Option<String>,
}

pub struct KvmHandle {
    status: Arc<Mutex<KvmStatus>>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    need_link: Arc<(Mutex<bool>, Condvar)>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    commands: Sender<Command>,
    thread: Option<thread::JoinHandle<()>>,
    aux_threads: Vec<thread::JoinHandle<()>>,
}

impl KvmHandle {
    pub fn status(&self) -> KvmStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn set_manual_suspend(&self, paused: bool) {
        let (tx, rx) = mpsc::channel();
        if self
            .commands
            .send(Command::ManualSuspend(paused, tx))
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_millis(250));
        }
    }

    pub fn set_remote_suspend(&self, session: Option<String>) {
        let _ = self.commands.send(Command::RemoteSuspend(session));
    }

    pub fn switch_to(&self, target: String) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.commands
            .send(Command::SwitchTo(target, tx))
            .map_err(|_| "KVM worker stopped".to_owned())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| "KVM switch timed out".to_owned())?
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        {
            let (lock, cvar) = &*self.stop_signal;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        {
            let (lock, cvar) = &*self.need_link;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        for (_, stream) in self.active_streams.lock().unwrap().drain() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let _ = self.commands.send(Command::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        for t in self.aux_threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for KvmHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start(settings: KvmSettings) -> Result<KvmHandle, String> {
    match settings.role {
        LinkRole::Hub => {
            let backend = platform_capture_backend(settings.kvm.windows_elevated_service)?;
            start_hub_with_backend(settings, backend)
        }
        LinkRole::Client => {
            let backend = platform_emulate_backend(settings.kvm.windows_elevated_service)?;
            start_client_with_backend(settings, backend)
        }
    }
}

pub fn start_hub_with_backend(
    settings: KvmSettings,
    backend: Box<dyn CaptureBackend>,
) -> Result<KvmHandle, String> {
    validate_device_id(&settings.device_id)?;
    let key = read_key(&settings.key_path).map_err(|e| format!("link key: {e}"))?;
    let listener = TcpListener::bind(&settings.listen_addr)
        .map_err(|e| format!("cannot listen KVM on {}: {e}", settings.listen_addr))?;

    let caps = backend.capabilities();
    let status = Arc::new(Mutex::new(KvmStatus {
        enabled: true,
        backend: caps.backend_name.clone(),
        active_device: settings.device_id.clone(),
        elevated_service: caps.elevated_service,
        permission_ok: caps.permission_ok,
        permission_hint: caps.permission_hint.clone(),
        ..Default::default()
    }));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let need_link = Arc::new((Mutex::new(false), Condvar::new()));
    let active_streams = Arc::new(Mutex::new(HashMap::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let mut aux_threads = Vec::new();

    {
        let (cmd_tx, stop, stop_signal, status) = (
            cmd_tx.clone(),
            stop.clone(),
            stop_signal.clone(),
            status.clone(),
        );
        aux_threads.push(thread::spawn(move || {
            accept_loop(listener, key, cmd_tx, stop, stop_signal, status);
        }));
    }

    let worker = HubWorker::new(
        settings,
        backend,
        status.clone(),
        cmd_tx.clone(),
        active_streams.clone(),
    )?;
    let thread = thread::spawn(move || worker.run(cmd_rx));

    Ok(KvmHandle {
        status,
        stop,
        stop_signal,
        need_link,
        active_streams,
        commands: cmd_tx,
        thread: Some(thread),
        aux_threads,
    })
}

pub fn start_client_with_backend(
    settings: KvmSettings,
    backend: Box<dyn EmulateBackend>,
) -> Result<KvmHandle, String> {
    validate_device_id(&settings.device_id)?;
    let key = read_key(&settings.key_path).map_err(|e| format!("link key: {e}"))?;

    let caps = backend.capabilities();
    let status = Arc::new(Mutex::new(KvmStatus {
        enabled: true,
        backend: caps.backend_name.clone(),
        active_device: settings.device_id.clone(),
        elevated_service: caps.elevated_service,
        permission_ok: caps.permission_ok,
        permission_hint: caps.permission_hint.clone(),
        ..Default::default()
    }));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let need_link = Arc::new((Mutex::new(true), Condvar::new()));
    let active_streams = Arc::new(Mutex::new(HashMap::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel();

    {
        let (cmd_tx, stop, stop_signal, status, need_link) = (
            cmd_tx.clone(),
            stop.clone(),
            stop_signal.clone(),
            status.clone(),
            need_link.clone(),
        );
        let (hub_addr, resolver) = (settings.hub_addr.clone(), settings.peer_resolver.clone());
        thread::spawn(move || {
            connect_loop(
                hub_addr,
                resolver,
                key,
                cmd_tx,
                stop,
                stop_signal,
                status,
                need_link,
            );
        });
    }

    let worker = ClientWorker::new(
        settings,
        backend,
        caps,
        status.clone(),
        cmd_tx.clone(),
        need_link.clone(),
        active_streams.clone(),
    )?;
    let thread = thread::spawn(move || worker.run(cmd_rx));

    Ok(KvmHandle {
        status,
        stop,
        stop_signal,
        need_link,
        active_streams,
        commands: cmd_tx,
        thread: Some(thread),
        aux_threads: Vec::new(),
    })
}

enum Command {
    Capture(CaptureEvent),
    Emulate(EmulateEvent),
    HubPeerConnected {
        stream: TcpStream,
        session: Session,
        hello: HelloMeta,
    },
    ClientConnected {
        stream: TcpStream,
        session: Session,
    },
    Packet(u64, KvmMessage),
    Closed(u64, String),
    ManualSuspend(bool, Sender<()>),
    RemoteSuspend(Option<String>),
    SwitchTo(String, Sender<Result<(), String>>),
    Stop,
}

struct HelloMeta {
    device_id: String,
    device_name: String,
    os: String,
    displays: Vec<crate::protocol::DisplayRect>,
    elevated: bool,
}

// ---------------------------------------------------------------------------
// Outbound coalescing queue

struct OutboundInner {
    queue: VecDeque<KvmMessage>,
    closed: bool,
}

/// Bounded queue that coalesces adjacent `PointerMotionRel` messages at the tail.
pub(crate) struct KvmOutboundQueue {
    inner: Mutex<OutboundInner>,
    ready: Condvar,
}

impl KvmOutboundQueue {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(OutboundInner {
                queue: VecDeque::with_capacity(64),
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn push(&self, msg: KvmMessage) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err("connection closed".into());
        }
        // Coalesce consecutive relative pointer motions to eliminate lag buildup.
        if let KvmMessage::PointerMotionRel { dx_fp16, dy_fp16 } = msg
            && let Some(KvmMessage::PointerMotionRel {
                dx_fp16: prev_dx,
                dy_fp16: prev_dy,
            }) = inner.queue.back_mut()
        {
            *prev_dx = prev_dx.saturating_add(dx_fp16);
            *prev_dy = prev_dy.saturating_add(dy_fp16);
            return Ok(());
        }
        if inner.queue.len() >= MAX_OUTBOUND_QUEUE {
            return Err("KVM outbound queue stalled".into());
        }
        inner.queue.push_back(msg);
        self.ready.notify_one();
        Ok(())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pop(&self) -> Option<KvmMessage> {
        let mut inner = self.inner.lock().unwrap();
        while inner.queue.is_empty() && !inner.closed {
            inner = self.ready.wait(inner).unwrap();
        }
        inner.queue.pop_front()
    }

    /// Pop the next outbound message, coalescing consecutive `PointerMotionRel`
    /// bursts within `min_interval` unless a non-motion event (button, scroll,
    /// key, enter/leave) is queued behind it.
    pub(crate) fn pop_paced(
        &self,
        last_motion: &mut Option<Instant>,
        min_interval: Duration,
    ) -> Option<KvmMessage> {
        let mut inner = self.inner.lock().unwrap();
        loop {
            if inner.closed {
                return None;
            }
            if inner.queue.is_empty() {
                inner = self.ready.wait(inner).unwrap();
                continue;
            }
            if inner.queue.len() == 1
                && matches!(
                    inner.queue.front(),
                    Some(KvmMessage::PointerMotionRel { .. })
                )
                && let Some(prev) = *last_motion
            {
                let elapsed = prev.elapsed();
                if elapsed < min_interval {
                    let (guard, timeout) = self
                        .ready
                        .wait_timeout(inner, min_interval - elapsed)
                        .unwrap();
                    inner = guard;
                    if !timeout.timed_out() {
                        continue;
                    }
                }
            }
            let msg = inner.queue.pop_front()?;
            if matches!(msg, KvmMessage::PointerMotionRel { .. }) {
                *last_motion = Some(Instant::now());
            }
            return Some(msg);
        }
    }

    pub(crate) fn close(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.closed = true;
        inner.queue.clear();
        self.ready.notify_all();
    }
}

struct KvmConnection {
    id: u64,
    stream: TcpStream,
    outbound: Arc<KvmOutboundQueue>,
    device_id: String,
    device_name: String,
    os: String,
    elevated: bool,
    rtt_ms: Option<u32>,
    last_ping: Instant,
    last_rx: Instant,
    pending_ping_since: Option<Instant>,
}

impl KvmConnection {
    #[allow(clippy::too_many_arguments)]
    fn open(
        id: u64,
        stream: TcpStream,
        session: Session,
        silence: Duration,
        commands: Sender<Command>,
        device_id: String,
        device_name: String,
        os: String,
        elevated: bool,
    ) -> Result<Self, String> {
        stream
            .set_read_timeout(Some(silence))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|e| e.to_string())?;
        let session = Arc::new(Mutex::new(session));
        let outbound = Arc::new(KvmOutboundQueue::new());

        let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
        let (w_session, w_cmd, w_queue) = (session.clone(), commands.clone(), outbound.clone());
        thread::spawn(move || {
            boost_kvm_thread();
            let mut last_motion = None;
            while let Some(msg) = w_queue.pop_paced(&mut last_motion, MOTION_PACING) {
                let encoded = match msg.encode() {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        let _ = w_cmd.send(Command::Closed(id, e));
                        return;
                    }
                };
                if let Err(e) = write_packet_fast(&mut writer, &w_session, &encoded) {
                    w_queue.close();
                    let _ = writer.shutdown(Shutdown::Both);
                    let _ = w_cmd.send(Command::Closed(id, e));
                    return;
                }
            }
        });

        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        thread::spawn(move || {
            boost_kvm_thread();
            let mut reader = BufReader::with_capacity(8192, reader);
            let mut plain = Vec::with_capacity(256);
            loop {
                match read_packet_buffered(&mut reader, &session, &mut plain)
                    .and_then(|()| KvmMessage::decode(&plain))
                {
                    Ok(msg) => {
                        if commands.send(Command::Packet(id, msg)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = commands.send(Command::Closed(id, e));
                        return;
                    }
                }
            }
        });

        let now = Instant::now();
        Ok(Self {
            id,
            stream,
            outbound,
            device_id,
            device_name,
            os,
            elevated,
            rtt_ms: None,
            last_ping: now,
            last_rx: now,
            pending_ping_since: None,
        })
    }

    fn send(&self, msg: KvmMessage) -> Result<(), String> {
        self.outbound.push(msg)
    }

    fn close(&self) {
        self.outbound.close();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

// ---------------------------------------------------------------------------
// Accept & Connect loops

struct HandshakeGuard(Arc<AtomicUsize>);
impl Drop for HandshakeGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_handshake(active: &Arc<AtomicUsize>) -> Option<HandshakeGuard> {
    let mut current = active.load(Ordering::Acquire);
    while current < MAX_PENDING_HANDSHAKES {
        match active.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(HandshakeGuard(active.clone())),
            Err(obs) => current = obs,
        }
    }
    None
}

fn wait_stop(stop_signal: &(Mutex<bool>, Condvar), duration: Duration) {
    let (lock, cvar) = stop_signal;
    let guard = lock.lock().unwrap();
    if *guard {
        return;
    }
    let _ = cvar.wait_timeout(guard, duration).unwrap();
}

fn responder_handshake(
    stream: TcpStream,
    key: &[u8; KEY_BYTES],
) -> Result<(TcpStream, Session, HelloMeta), String> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let (mut stream, session) = handshake_with_deadline(stream, false, key, deadline)?;
    let session = Mutex::new(session);
    let plain = read_packet_deadline(&mut stream, &session, deadline)?;
    let msg = KvmMessage::decode(&plain)?;
    let hello = match msg {
        KvmMessage::Hello {
            proto_ver,
            device_id,
            device_name,
            os,
            displays,
            elevated,
        } => {
            if proto_ver != KVM_PROTO_VERSION {
                return Err(format!(
                    "KVM protocol mismatch: peer {proto_ver}, local {KVM_PROTO_VERSION}"
                ));
            }
            HelloMeta {
                device_id,
                device_name,
                os,
                displays,
                elevated,
            }
        }
        _ => return Err("KVM peer did not start with Hello".into()),
    };
    Ok((stream, session.into_inner().unwrap(), hello))
}

fn accept_loop(
    listener: TcpListener,
    key: [u8; KEY_BYTES],
    commands: Sender<Command>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    status: Arc<Mutex<KvmStatus>>,
) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let active_handshakes = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let Some(guard) = try_acquire_handshake(&active_handshakes) else {
                    drop(stream);
                    continue;
                };
                let (commands, stop, status) = (commands.clone(), stop.clone(), status.clone());
                thread::spawn(move || {
                    let _guard = guard;
                    let _ = stream.set_nonblocking(false);
                    match responder_handshake(stream, &key) {
                        Ok((stream, session, hello)) => {
                            if !stop.load(Ordering::Acquire) {
                                let _ = commands.send(Command::HubPeerConnected {
                                    stream,
                                    session,
                                    hello,
                                });
                            }
                        }
                        Err(e) => {
                            let mut s = status.lock().unwrap();
                            if s.peers.is_empty() {
                                s.last_error = Some(e);
                            }
                        }
                    }
                });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => wait_stop(&stop_signal, IDLE_POLL),
            Err(e) => {
                status.lock().unwrap().last_error = Some(format!("accept: {e}"));
                wait_stop(&stop_signal, Duration::from_secs(1));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn connect_loop(
    hub_addr: String,
    resolver: Option<PeerResolver>,
    key: [u8; KEY_BYTES],
    commands: Sender<Command>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    status: Arc<Mutex<KvmStatus>>,
    need_link: Arc<(Mutex<bool>, Condvar)>,
) {
    let mut backoff = Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) {
        {
            let (lock, cvar) = &*need_link;
            let mut needed = lock.lock().unwrap();
            while !*needed && !stop.load(Ordering::Acquire) {
                needed = cvar.wait(needed).unwrap();
            }
            if stop.load(Ordering::Acquire) {
                return;
            }
        }
        let target = if !hub_addr.trim().is_empty() {
            match dial(&hub_addr, &key) {
                Ok(ok) => Ok(ok),
                Err(primary_err) => {
                    if let Some(resolved) = resolver
                        .as_ref()
                        .and_then(|r| r())
                        .filter(|addr| addr != &hub_addr)
                    {
                        dial(&resolved, &key).map_err(|_| primary_err)
                    } else {
                        Err(primary_err)
                    }
                }
            }
        } else if let Some(resolved) = resolver.as_ref().and_then(|r| r()) {
            dial(&resolved, &key)
        } else {
            Err("hub address is empty and no hub discovered on LAN".into())
        };

        match target {
            Ok((stream, session)) => {
                backoff = Duration::from_secs(1);
                {
                    let (lock, _) = &*need_link;
                    *lock.lock().unwrap() = false;
                }
                if commands
                    .send(Command::ClientConnected { stream, session })
                    .is_err()
                {
                    return;
                }
            }
            Err(e) => {
                status.lock().unwrap().last_error = Some(e);
                wait_stop(&stop_signal, backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
}

fn dial(addr: &str, key: &[u8; KEY_BYTES]) -> Result<(TcpStream, Session), String> {
    let addrs = addr
        .to_socket_addrs()
        .map_err(|e| format!("invalid KVM hub address {addr}: {e}"))?;
    let mut last = format!("no address for {addr}");
    for sock in addrs {
        match TcpStream::connect_timeout(&sock, KVM_CONNECT_TIMEOUT) {
            Ok(stream) => {
                return handshake_with_deadline(
                    stream,
                    true,
                    key,
                    Instant::now() + HANDSHAKE_TIMEOUT,
                );
            }
            Err(e) => last = format!("connect {sock}: {e}"),
        }
    }
    Err(last)
}

// ---------------------------------------------------------------------------
// Hub worker

struct HubWorker {
    settings: KvmSettings,
    backend: Box<dyn CaptureBackend>,
    router: HubRouter,
    guard: SwitchGuard,
    status: Arc<Mutex<KvmStatus>>,
    commands: Sender<Command>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    connections: HashMap<u64, KvmConnection>,
    device_to_conn: HashMap<String, u64>,
    next_conn_id: u64,
    manual_suspend: bool,
    remote_suspend: Option<String>,
}

impl HubWorker {
    fn new(
        settings: KvmSettings,
        mut backend: Box<dyn CaptureBackend>,
        status: Arc<Mutex<KvmStatus>>,
        commands: Sender<Command>,
        active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    ) -> Result<Self, String> {
        let (cap_tx, cap_rx) = mpsc::channel();
        backend.start(cap_tx)?;
        let forward = commands.clone();
        thread::spawn(move || {
            while let Ok(ev) = cap_rx.recv() {
                if forward.send(Command::Capture(ev)).is_err() {
                    break;
                }
            }
        });
        let displays = backend.displays();
        let router = HubRouter::new(
            settings.device_id.clone(),
            &settings.topology,
            &settings.kvm,
            displays,
        );
        let guard = SwitchGuard::new(settings.kvm.switch_delay_ms, settings.kvm.double_tap_ms);
        if settings.kvm.prevent_sleep {
            backend.set_prevent_sleep(true);
        }
        Ok(Self {
            settings,
            backend,
            router,
            guard,
            status,
            commands,
            active_streams,
            connections: HashMap::new(),
            device_to_conn: HashMap::new(),
            next_conn_id: 0,
            manual_suspend: false,
            remote_suspend: None,
        })
    }

    fn run(mut self, inbox: Receiver<Command>) {
        boost_kvm_thread();
        let mut pending: Option<Command> = None;
        let mut last_tick = Instant::now();
        loop {
            let next = if let Some(cmd) = pending.take() {
                Ok(cmd)
            } else {
                inbox.recv_timeout(TICK)
            };
            match next {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Command::Capture(CaptureEvent::PointerMotionRel {
                    mut dx_fp16,
                    mut dy_fp16,
                })) => {
                    while let Ok(more) = inbox.try_recv() {
                        match more {
                            Command::Capture(CaptureEvent::PointerMotionRel {
                                dx_fp16: x,
                                dy_fp16: y,
                            }) => {
                                dx_fp16 = dx_fp16.saturating_add(x);
                                dy_fp16 = dy_fp16.saturating_add(y);
                            }
                            other => {
                                pending = Some(other);
                                break;
                            }
                        }
                    }
                    self.capture_event(CaptureEvent::PointerMotionRel { dx_fp16, dy_fp16 });
                }
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if last_tick.elapsed() >= TICK {
                last_tick = Instant::now();
                self.timers();
            }
        }
        let actions = self.router.force_return_local();
        let _ = self.apply_actions(actions);
        self.backend.set_prevent_sleep(false);
        self.backend.stop();
        for (_, conn) in self.connections.drain() {
            conn.close();
        }
        self.active_streams.lock().unwrap().clear();
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::HubPeerConnected {
                stream,
                session,
                hello,
            } => self.peer_connected(stream, session, hello),
            Command::Packet(conn_id, msg) => self.peer_message(conn_id, msg),
            Command::Closed(conn_id, err) => self.peer_closed(conn_id, err),
            Command::Capture(ev) => self.capture_event(ev),
            Command::ManualSuspend(paused, ack) => {
                self.manual_suspend = paused;
                self.sync_suspend();
                let _ = ack.send(());
            }
            Command::RemoteSuspend(session) => {
                self.remote_suspend = session;
                self.sync_suspend();
            }
            Command::SwitchTo(target, reply) => {
                let res = self.router.switch_to(&target).and_then(|actions| {
                    let result = self.apply_actions(actions);
                    self.refresh_status();
                    result
                });
                let _ = reply.send(res);
            }
            Command::Emulate(_) | Command::ClientConnected { .. } | Command::Stop => {}
        }
    }

    fn sync_suspend(&mut self) {
        let active = self.manual_suspend || self.remote_suspend.is_some();
        let actions = self.router.set_suspended(active);
        let _ = self.apply_actions(actions);
        if self.settings.kvm.prevent_sleep {
            self.backend.set_prevent_sleep(!active);
        }
        self.refresh_barriers();
        self.refresh_status();
    }

    fn peer_connected(&mut self, stream: TcpStream, session: Session, hello: HelloMeta) {
        if self.router.active_peer() == Some(hello.device_id.as_str()) {
            let acts = self.router.on_peer_reconnected(&hello.device_id);
            let _ = self.apply_actions(acts);
        }
        if let Some(old_id) = self.device_to_conn.remove(&hello.device_id)
            && let Some(old) = self.connections.remove(&old_id)
        {
            old.close();
            self.active_streams.lock().unwrap().remove(&old_id);
        }
        self.next_conn_id += 1;
        let conn_id = self.next_conn_id;
        let cloned = stream.try_clone().ok();
        let opened = KvmConnection::open(
            conn_id,
            stream,
            session,
            self.settings.silence_timeout,
            self.commands.clone(),
            hello.device_id.clone(),
            hello.device_name.clone(),
            hello.os.clone(),
            hello.elevated,
        );
        match opened {
            Ok(conn) => {
                let welcome = KvmMessage::Welcome {
                    accepted: true,
                    reason: None,
                    heartbeat_ms: KVM_HEARTBEAT.as_millis() as u32,
                    hub_device_id: self.settings.device_id.clone(),
                    hub_device_name: self.settings.device_name.clone(),
                };
                if let Err(e) = conn.send(welcome) {
                    conn.close();
                    self.status.lock().unwrap().last_error = Some(e);
                    return;
                }
                if let Some(c) = cloned {
                    self.active_streams.lock().unwrap().insert(conn_id, c);
                }
                self.device_to_conn.insert(hello.device_id.clone(), conn_id);
                self.connections.insert(conn_id, conn);
                self.status.lock().unwrap().last_error = None;
                self.router
                    .on_peer_connected(hello.device_id, hello.displays);
                self.refresh_barriers();
                self.refresh_status();
            }
            Err(e) => {
                self.status.lock().unwrap().last_error = Some(e);
            }
        }
    }

    fn peer_message(&mut self, conn_id: u64, msg: KvmMessage) {
        let Some(device_id) = self.connections.get_mut(&conn_id).map(|c| {
            c.last_rx = Instant::now();
            c.pending_ping_since = None;
            c.device_id.clone()
        }) else {
            return;
        };
        match msg {
            KvmMessage::DisplaysChanged { displays } => {
                self.router.on_peer_displays_changed(&device_id, displays);
            }
            KvmMessage::LeaveRequest {
                exit_edge,
                norm_pos_q16,
                seq,
            } => {
                let actions =
                    self.router
                        .on_peer_leave_request(&device_id, exit_edge, norm_pos_q16, seq, 0);
                if !actions.is_empty() {
                    let _ = self.apply_actions(actions);
                    self.refresh_status();
                }
            }
            KvmMessage::Ping { ts_ms } => {
                if let Some(conn) = self.connections.get(&conn_id) {
                    let _ = conn.send(KvmMessage::Pong { ts_ms });
                }
            }
            KvmMessage::Pong { ts_ms } => {
                let now_ms = unix_millis();
                if let Some(conn) = self.connections.get_mut(&conn_id) {
                    conn.rtt_ms = Some(now_ms.saturating_sub(ts_ms).min(u32::MAX as u64) as u32);
                }
                self.refresh_status();
            }
            _ => {}
        }
    }

    fn peer_closed(&mut self, conn_id: u64, err: String) {
        let Some(conn) = self.connections.remove(&conn_id) else {
            return;
        };
        conn.close();
        self.active_streams.lock().unwrap().remove(&conn_id);
        if self.device_to_conn.get(&conn.device_id) == Some(&conn_id) {
            self.device_to_conn.remove(&conn.device_id);
            let actions = self.router.on_peer_disconnected(&conn.device_id);
            let _ = self.apply_actions(actions);
            self.refresh_barriers();
        }
        self.refresh_status();
        if self.connections.is_empty() {
            self.status.lock().unwrap().last_error = Some(err);
        }
    }

    fn capture_event(&mut self, ev: CaptureEvent) {
        let hot_pointer = matches!(
            ev,
            CaptureEvent::PointerMotionRel { .. }
                | CaptureEvent::PointerButton { .. }
                | CaptureEvent::PointerScroll { .. }
        );
        let actions = match ev {
            CaptureEvent::EdgeCrossed {
                capture_id,
                edge,
                norm_pos_q16,
                lock_state,
            } => {
                if self.guard.on_edge_hit(edge, Instant::now()) {
                    let acts = self.router.on_local_edge_crossed(
                        capture_id,
                        edge,
                        norm_pos_q16,
                        lock_state,
                    );
                    if acts.is_empty() {
                        // Neighbor offline or locked -> immediately release this
                        // exact portal capture near the edge without resetting lock.
                        self.router
                            .reject_local_edge_crossing(capture_id, edge, norm_pos_q16)
                    } else {
                        acts
                    }
                } else {
                    self.router
                        .reject_local_edge_crossing(capture_id, edge, norm_pos_q16)
                }
            }
            CaptureEvent::PointerMotionRel { dx_fp16, dy_fp16 } => {
                self.router.on_captured_motion(dx_fp16, dy_fp16)
            }
            CaptureEvent::PointerButton { button, pressed } => {
                self.router.on_captured_button(button, pressed)
            }
            CaptureEvent::PointerScroll { dx_v120, dy_v120 } => {
                self.router.on_captured_scroll(dx_v120, dy_v120)
            }
            CaptureEvent::KeyEvent {
                usage_page,
                usage,
                pressed,
            } => self.router.on_captured_key(usage_page, usage, pressed),
            CaptureEvent::DisplaysChanged(displays) => {
                self.router.set_local_displays(displays);
                self.refresh_barriers();
                Vec::new()
            }
            CaptureEvent::CaptureCancelled { capture_id } => {
                self.router.on_capture_cancelled(capture_id)
            }
            CaptureEvent::BackendError(err) => {
                self.status.lock().unwrap().last_error = Some(err);
                self.router.force_return_local()
            }
        };
        let _ = self.apply_actions(actions);
        if !hot_pointer {
            self.refresh_status();
        }
    }

    fn apply_actions(&mut self, actions: Vec<RouterAction>) -> Result<(), String> {
        let mut first_err: Option<String> = None;
        for action in actions {
            match action {
                RouterAction::SendToPeer { device_id, message } => {
                    let is_enter = matches!(message, KvmMessage::Enter { .. });
                    if let Some(&conn_id) = self.device_to_conn.get(&device_id)
                        && let Some(conn) = self.connections.get_mut(&conn_id)
                    {
                        if let Err(e) = conn.send(message) {
                            self.peer_closed(conn_id, e);
                            continue;
                        }
                        // Probe peer liveness immediately upon Enter so half-open
                        // TCP sockets are detected within a few seconds rather than
                        // stranding input capture until the full silence timeout.
                        if is_enter {
                            let now = Instant::now();
                            conn.last_ping = now;
                            conn.pending_ping_since.get_or_insert(now);
                            let _ = conn.send(KvmMessage::Ping {
                                ts_ms: unix_millis(),
                            });
                        }
                    }
                }
                RouterAction::BeginLocalCapture => {
                    if let Err(e) = self.backend.begin_capture() {
                        self.status.lock().unwrap().last_error = Some(e.clone());
                        first_err.get_or_insert(e);
                        // Roll back router state immediately so active_peer never
                        // points at a peer while local input is uncaptured.
                        let rollback = self.router.force_return_local();
                        let _ = self.apply_actions(rollback);
                        break;
                    }
                }
                RouterAction::ReleaseLocalCapture { x, y, capture_id } => {
                    if let Err(e) = self.backend.release_capture(x, y, capture_id) {
                        self.status.lock().unwrap().last_error = Some(e.clone());
                        first_err.get_or_insert(e);
                    }
                }
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn refresh_barriers(&mut self) {
        if self.router.is_suspended() {
            let _ = self.backend.set_barriers(Vec::new());
            return;
        }
        let displays = self.backend.displays();
        let active_edges = self
            .router
            .topology()
            .active_edges(self.router.topology().hub_id(), self.router.online_peers());
        let mut barriers = Vec::new();
        for (edge, peer_id) in active_edges {
            let filter = self
                .router
                .topology()
                .peer_config(&peer_id)
                .and_then(|c| c.edge_monitor.as_deref());
            barriers.extend(outer_edge_segments(
                &displays,
                edge,
                filter,
                self.settings.kvm.corner_dead_zone_px,
            ));
        }
        if let Err(e) = self.backend.set_barriers(barriers) {
            self.status.lock().unwrap().last_error = Some(e);
        }
    }

    fn timers(&mut self) {
        let caps = self.backend.capabilities();
        {
            let mut s = self.status.lock().unwrap();
            if s.permission_ok != caps.permission_ok
                || s.permission_hint != caps.permission_hint
                || s.backend != caps.backend_name
            {
                s.backend = caps.backend_name;
                s.elevated_service = caps.elevated_service;
                s.permission_ok = caps.permission_ok;
                s.permission_hint = caps.permission_hint;
            }
        }
        let now = Instant::now();
        let ts_ms = unix_millis();
        let active_peer_id = self.router.active_peer().map(str::to_owned);
        let mut stale_active_conn: Option<u64> = None;
        for conn in self.connections.values_mut() {
            if active_peer_id.as_deref() == Some(conn.device_id.as_str())
                && let Some(sent_at) = conn.pending_ping_since
                && now.duration_since(sent_at) >= ACTIVE_PEER_LIVENESS_TIMEOUT
                && conn.last_rx < sent_at
            {
                stale_active_conn = Some(conn.id);
                continue;
            }
            if now.duration_since(conn.last_ping) >= KVM_HEARTBEAT {
                conn.last_ping = now;
                conn.pending_ping_since.get_or_insert(now);
                let _ = conn.send(KvmMessage::Ping { ts_ms });
            }
        }
        if let Some(conn_id) = stale_active_conn {
            self.peer_closed(conn_id, "active KVM peer unresponsive".into());
        }
    }

    fn refresh_status(&self) {
        let caps = self.backend.capabilities();
        let mut peers: Vec<KvmPeerRuntime> = self
            .connections
            .values()
            .map(|c| KvmPeerRuntime {
                device_id: c.device_id.clone(),
                device_name: c.device_name.clone(),
                os: c.os.clone(),
                rtt_ms: c.rtt_ms,
                elevated: c.elevated,
            })
            .collect();
        peers.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        let mut s = self.status.lock().unwrap();
        s.backend = caps.backend_name;
        s.elevated_service = caps.elevated_service;
        s.permission_ok = caps.permission_ok;
        s.permission_hint = caps.permission_hint;
        s.active_device = self.router.active_device().to_owned();
        s.locked_to_screen = self.router.is_locked();
        s.suspended = self.router.is_suspended();
        s.suspended_by = if self.manual_suspend {
            Some("manual".into())
        } else {
            self.remote_suspend.clone()
        };
        s.peers = peers;
    }
}

// ---------------------------------------------------------------------------
// Client worker

#[derive(Debug, Clone, Copy)]
struct ActiveKeyRepeat {
    usage_page: u8,
    usage: u16,
    next_fire: Instant,
    interval: Duration,
}

struct ClientWorker {
    settings: KvmSettings,
    backend: Box<dyn EmulateBackend>,
    caps: PlatformCapabilities,
    status: Arc<Mutex<KvmStatus>>,
    commands: Sender<Command>,
    need_link: Arc<(Mutex<bool>, Condvar)>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    connection: Option<KvmConnection>,
    next_conn_id: u64,
    active_controlled: bool,
    current_seq: u32,
    last_leave_sent: [Option<Instant>; 4],
    held_keys: HashSet<(u8, u16)>,
    key_repeat: Option<ActiveKeyRepeat>,
    repeat_params: (Duration, Duration),
    manual_suspend: bool,
    remote_suspend: Option<String>,
}

impl ClientWorker {
    fn new(
        settings: KvmSettings,
        mut backend: Box<dyn EmulateBackend>,
        caps: PlatformCapabilities,
        status: Arc<Mutex<KvmStatus>>,
        commands: Sender<Command>,
        need_link: Arc<(Mutex<bool>, Condvar)>,
        active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    ) -> Result<Self, String> {
        let (em_tx, em_rx) = mpsc::channel();
        backend.start(em_tx)?;
        let forward = commands.clone();
        thread::spawn(move || {
            while let Ok(ev) = em_rx.recv() {
                if forward.send(Command::Emulate(ev)).is_err() {
                    break;
                }
            }
        });
        if settings.kvm.prevent_sleep {
            backend.set_prevent_sleep(true);
        }
        let repeat_params = backend.key_repeat_params();
        Ok(Self {
            settings,
            backend,
            caps,
            status,
            commands,
            need_link,
            active_streams,
            connection: None,
            next_conn_id: 0,
            active_controlled: false,
            current_seq: 0,
            last_leave_sent: [None; 4],
            held_keys: HashSet::new(),
            key_repeat: None,
            repeat_params,
            manual_suspend: false,
            remote_suspend: None,
        })
    }

    fn clear_key_repeat(&mut self) {
        self.held_keys.clear();
        self.key_repeat = None;
    }

    fn next_wait_timeout(&self, last_tick: Instant) -> Duration {
        let tick_rem = TICK.saturating_sub(last_tick.elapsed());
        if self.active_controlled
            && let Some(rep) = self.key_repeat
        {
            let rep_rem = rep.next_fire.saturating_duration_since(Instant::now());
            tick_rem.min(rep_rem)
        } else {
            tick_rem
        }
    }

    fn poll_key_repeat(&mut self) {
        if !self.active_controlled {
            self.clear_key_repeat();
            return;
        }
        let now = Instant::now();
        if let Some(rep) = self.key_repeat.as_mut()
            && now >= rep.next_fire
        {
            let (page, usage, interval) = (rep.usage_page, rep.usage, rep.interval);
            rep.next_fire = now + interval;
            let _ = self.backend.key(page, usage, true);
        }
    }

    fn run(mut self, inbox: Receiver<Command>) {
        boost_kvm_thread();
        let mut pending: Option<Command> = None;
        let mut last_tick = Instant::now();
        loop {
            let next = if let Some(cmd) = pending.take() {
                Ok(cmd)
            } else {
                inbox.recv_timeout(self.next_wait_timeout(last_tick))
            };
            match next {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Command::Packet(
                    conn_id,
                    KvmMessage::PointerMotionRel {
                        mut dx_fp16,
                        mut dy_fp16,
                    },
                )) => {
                    while let Ok(more) = inbox.try_recv() {
                        match more {
                            Command::Packet(
                                cid,
                                KvmMessage::PointerMotionRel {
                                    dx_fp16: x,
                                    dy_fp16: y,
                                },
                            ) if cid == conn_id => {
                                dx_fp16 = dx_fp16.saturating_add(x);
                                dy_fp16 = dy_fp16.saturating_add(y);
                            }
                            other => {
                                pending = Some(other);
                                break;
                            }
                        }
                    }
                    self.handle(Command::Packet(
                        conn_id,
                        KvmMessage::PointerMotionRel { dx_fp16, dy_fp16 },
                    ));
                }
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.poll_key_repeat();
            if last_tick.elapsed() >= TICK {
                last_tick = Instant::now();
                self.timers();
            }
        }
        self.clear_key_repeat();
        let _ = self.backend.release_all();
        if self.active_controlled {
            let _ = self.backend.leave();
        }
        self.backend.set_prevent_sleep(false);
        self.backend.stop();
        if let Some(conn) = self.connection.take() {
            conn.close();
        }
        self.active_streams.lock().unwrap().clear();
    }

    fn is_suspended(&self) -> bool {
        self.manual_suspend || self.remote_suspend.is_some()
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::ClientConnected { stream, session } => self.connected(stream, session),
            Command::Packet(conn_id, msg) => {
                if self.connection.as_ref().is_some_and(|c| c.id == conn_id) {
                    self.hub_message(msg);
                }
            }
            Command::Closed(conn_id, err) => {
                if self.connection.as_ref().is_some_and(|c| c.id == conn_id) {
                    self.disconnected(err);
                }
            }
            Command::Emulate(ev) => self.emulate_event(ev),
            Command::ManualSuspend(paused, ack) => {
                self.manual_suspend = paused;
                self.sync_suspend();
                let _ = ack.send(());
            }
            Command::RemoteSuspend(session) => {
                self.remote_suspend = session;
                self.sync_suspend();
            }
            Command::SwitchTo(_, reply) => {
                let _ = reply.send(Err("switch_to is only supported on the Hub".into()));
            }
            Command::Capture(_) | Command::HubPeerConnected { .. } | Command::Stop => {}
        }
    }

    fn sync_suspend(&mut self) {
        let paused = self.is_suspended();
        if paused && self.active_controlled {
            self.clear_key_repeat();
            let _ = self.backend.release_all();
            let _ = self.backend.leave();
            self.active_controlled = false;
        }
        if self.settings.kvm.prevent_sleep {
            self.backend.set_prevent_sleep(!paused);
        }
        let mut s = self.status.lock().unwrap();
        s.suspended = paused;
        s.suspended_by = if self.manual_suspend {
            Some("manual".into())
        } else {
            self.remote_suspend.clone()
        };
    }

    fn connected(&mut self, stream: TcpStream, session: Session) {
        if let Some(old) = self.connection.take() {
            old.close();
        }
        self.next_conn_id += 1;
        let conn_id = self.next_conn_id;
        let cloned = stream.try_clone().ok();
        let opened = KvmConnection::open(
            conn_id,
            stream,
            session,
            self.settings.silence_timeout,
            self.commands.clone(),
            "hub".into(),
            "Hub".into(),
            "hub".into(),
            false,
        );
        match opened {
            Ok(conn) => {
                let hello = KvmMessage::Hello {
                    proto_ver: KVM_PROTO_VERSION,
                    device_id: self.settings.device_id.clone(),
                    device_name: self.settings.device_name.clone(),
                    os: std::env::consts::OS.into(),
                    displays: self.backend.displays(),
                    elevated: self.caps.elevated_service,
                };
                if let Err(e) = conn.send(hello) {
                    conn.close();
                    self.disconnected(e);
                    return;
                }
                if let Some(c) = cloned {
                    self.active_streams.lock().unwrap().insert(conn_id, c);
                }
                self.connection = Some(conn);
            }
            Err(e) => self.disconnected(e),
        }
    }

    fn disconnected(&mut self, err: String) {
        if let Some(conn) = self.connection.take() {
            conn.close();
        }
        self.active_streams.lock().unwrap().clear();
        if self.active_controlled {
            self.clear_key_repeat();
            let _ = self.backend.release_all();
            let _ = self.backend.leave();
            self.active_controlled = false;
        }
        {
            let (lock, cvar) = &*self.need_link;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let mut s = self.status.lock().unwrap();
        s.peers.clear();
        s.last_error = Some(err);
    }

    fn hub_message(&mut self, msg: KvmMessage) {
        match msg {
            KvmMessage::Welcome {
                accepted,
                reason,
                hub_device_id,
                hub_device_name,
                ..
            } => {
                if !accepted {
                    self.disconnected(reason.unwrap_or_else(|| "rejected by Hub".into()));
                    return;
                }
                let id = if hub_device_id.trim().is_empty() {
                    "hub".to_owned()
                } else {
                    hub_device_id
                };
                let name = if hub_device_name.trim().is_empty() {
                    id.clone()
                } else {
                    hub_device_name
                };
                let caps = self.backend.capabilities();
                let mut s = self.status.lock().unwrap();
                s.backend = caps.backend_name;
                s.elevated_service = caps.elevated_service;
                s.permission_ok = caps.permission_ok;
                s.permission_hint = caps.permission_hint;
                s.last_error = None;
                s.peers = vec![KvmPeerRuntime {
                    device_id: id,
                    device_name: name,
                    os: "hub".into(),
                    rtt_ms: None,
                    elevated: false,
                }];
            }
            KvmMessage::WakeDisplay => {
                if !self.is_suspended() {
                    self.backend.wake_display();
                }
            }
            KvmMessage::Enter {
                entry_edge,
                norm_pos_q16,
                lock_state,
                seq,
            } => {
                if self.is_suspended() {
                    return;
                }
                self.current_seq = seq;
                self.active_controlled = true;
                self.last_leave_sent = [None; 4];
                self.clear_key_repeat();
                if self.backend.needs_client_key_repeat() {
                    self.repeat_params = self.backend.key_repeat_params();
                }
                let _ = self.backend.enter(entry_edge, norm_pos_q16, lock_state);
            }
            KvmMessage::Leave { seq } => {
                self.current_seq = seq;
                self.clear_key_repeat();
                let _ = self.backend.release_all();
                let _ = self.backend.leave();
                self.active_controlled = false;
            }
            KvmMessage::PointerMotionRel { dx_fp16, dy_fp16 } if self.active_controlled => {
                let _ = self.backend.motion_rel(dx_fp16, dy_fp16);
            }
            KvmMessage::PointerButton { button, pressed } if self.active_controlled => {
                let _ = self.backend.button(button, pressed);
            }
            KvmMessage::PointerScroll { dx_v120, dy_v120 } if self.active_controlled => {
                let _ = self.backend.scroll(dx_v120, dy_v120);
            }
            KvmMessage::KeyEvent {
                usage_page,
                usage,
                pressed,
            } if self.active_controlled => {
                if pressed {
                    let is_fresh = self.held_keys.insert((usage_page, usage));
                    if !is_fresh {
                        // Hub OS already delivers typematic repeats (e.g. X11/Windows Hub);
                        // cancel any local synthetic repeat for this key to prevent 2x repeats.
                        if self
                            .key_repeat
                            .is_some_and(|r| r.usage_page == usage_page && r.usage == usage)
                        {
                            self.key_repeat = None;
                        }
                    } else if self.backend.needs_client_key_repeat() {
                        if is_repeatable_hid(usage_page, usage) {
                            let (delay, interval) = self.repeat_params;
                            self.key_repeat = Some(ActiveKeyRepeat {
                                usage_page,
                                usage,
                                next_fire: Instant::now() + delay,
                                interval,
                            });
                        } else if modifier_key_bit(usage_page, usage) == 0 {
                            self.key_repeat = None;
                        }
                    }
                } else {
                    self.held_keys.remove(&(usage_page, usage));
                    if self
                        .key_repeat
                        .is_some_and(|r| r.usage_page == usage_page && r.usage == usage)
                    {
                        self.key_repeat = None;
                    }
                }
                let _ = self.backend.key(usage_page, usage, pressed);
            }
            KvmMessage::ReleaseAll => {
                self.clear_key_repeat();
                let _ = self.backend.release_all();
            }
            KvmMessage::Ping { ts_ms } => {
                if let Some(conn) = &self.connection {
                    let _ = conn.send(KvmMessage::Pong { ts_ms });
                }
            }
            KvmMessage::Pong { ts_ms } => {
                let rtt = unix_millis().saturating_sub(ts_ms).min(u32::MAX as u64) as u32;
                let mut s = self.status.lock().unwrap();
                if let Some(hub) = s.peers.first_mut() {
                    hub.rtt_ms = Some(rtt);
                }
            }
            _ => {}
        }
    }

    fn emulate_event(&mut self, ev: EmulateEvent) {
        match ev {
            EmulateEvent::LeaveRequested {
                exit_edge,
                norm_pos_q16,
            } => {
                let now = Instant::now();
                let slot = exit_edge as usize;
                let throttled = self.last_leave_sent[slot]
                    .is_some_and(|at| now.duration_since(at) < LEAVE_REQUEST_COOLDOWN);
                if !throttled
                    && self.active_controlled
                    && let Some(conn) = &self.connection
                {
                    self.last_leave_sent[slot] = Some(now);
                    let _ = conn.send(KvmMessage::LeaveRequest {
                        exit_edge,
                        norm_pos_q16,
                        seq: self.current_seq,
                    });
                }
            }
            EmulateEvent::DisplaysChanged(displays) => {
                if let Some(conn) = &self.connection {
                    let _ = conn.send(KvmMessage::DisplaysChanged { displays });
                }
            }
            EmulateEvent::BackendError(e) => {
                self.status.lock().unwrap().last_error = Some(e);
            }
        }
    }

    fn timers(&mut self) {
        let caps = self.backend.capabilities();
        {
            let mut s = self.status.lock().unwrap();
            if s.backend != caps.backend_name
                || s.elevated_service != caps.elevated_service
                || s.permission_ok != caps.permission_ok
                || s.permission_hint != caps.permission_hint
            {
                s.backend = caps.backend_name;
                s.elevated_service = caps.elevated_service;
                s.permission_ok = caps.permission_ok;
                s.permission_hint = caps.permission_hint;
            }
        }
        let now = Instant::now();
        if let Some(conn) = &mut self.connection
            && now.duration_since(conn.last_ping) >= KVM_HEARTBEAT
        {
            conn.last_ping = now;
            let _ = conn.send(KvmMessage::Ping {
                ts_ms: unix_millis(),
            });
        }
    }
}

fn boost_kvm_thread() {
    #[cfg(windows)]
    crate::backend::windows::boost_current_thread_priority();
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{EmulatedOp, FakeCaptureBackend, FakeEmulateBackend};
    use crate::hid::{HID_KEY_LEFT_CTRL, HID_KEY_LEFT_SUPER, USAGE_PAGE_KEYBOARD};
    use crate::protocol::{DisplayRect, Edge, MouseButton, f64_to_fp16};
    use toolbox_core::{GridCell, LinkPeerConfig, ModifierMap};
    use toolbox_link_net::{generate_key, write_key};

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if pred() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn outbound_queue_coalesces_consecutive_pointer_motion_only() {
        let q = KvmOutboundQueue::new();
        q.push(KvmMessage::PointerMotionRel {
            dx_fp16: 100,
            dy_fp16: -50,
        })
        .unwrap();
        q.push(KvmMessage::PointerMotionRel {
            dx_fp16: 25,
            dy_fp16: 10,
        })
        .unwrap();
        q.push(KvmMessage::PointerButton {
            button: MouseButton::Left,
            pressed: true,
        })
        .unwrap();
        q.push(KvmMessage::PointerMotionRel {
            dx_fp16: 5,
            dy_fp16: 5,
        })
        .unwrap();

        assert_eq!(
            q.pop(),
            Some(KvmMessage::PointerMotionRel {
                dx_fp16: 125,
                dy_fp16: -40
            })
        );
        assert_eq!(
            q.pop(),
            Some(KvmMessage::PointerButton {
                button: MouseButton::Left,
                pressed: true
            })
        );
        assert_eq!(
            q.pop(),
            Some(KvmMessage::PointerMotionRel {
                dx_fp16: 5,
                dy_fp16: 5
            })
        );
    }

    #[test]
    fn loopback_hub_routes_input_across_two_clients_and_releases_on_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("link.key");
        write_key(&key_path, &generate_key()).unwrap();
        let addr = format!("127.0.0.1:{}", free_port());

        let hub_display = vec![DisplayRect {
            name: "HDMI-A-1".into(),
            x: 0,
            y: 0,
            width: 2048,
            height: 1152,
            scale_pct: 100,
            primary: true,
        }];
        let client_display = vec![DisplayRect {
            name: "DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            scale_pct: 150,
            primary: true,
        }];

        let hub_backend = FakeCaptureBackend::new(hub_display);
        let w11_backend = FakeEmulateBackend::new(client_display.clone());
        let mbp_backend = FakeEmulateBackend::new(client_display);

        let topo = LinkTopologyConfig {
            hub_cell: GridCell::new(2, 2),
            peers: vec![
                LinkPeerConfig {
                    device_id: "w11".into(),
                    device_name: "sean-win".into(),
                    cell: GridCell::new(2, 3),
                    ..Default::default()
                },
                LinkPeerConfig {
                    device_id: "mbp".into(),
                    device_name: "sean-mac".into(),
                    cell: GridCell::new(3, 3),
                    modifier_map: ModifierMap::swap_ctrl_super(),
                    ..Default::default()
                },
            ],
        };

        let hub = start_hub_with_backend(
            KvmSettings {
                role: LinkRole::Hub,
                listen_addr: addr.clone(),
                hub_addr: String::new(),
                key_path: key_path.clone(),
                device_id: "u26".into(),
                device_name: "sean-ubuntu".into(),
                kvm: LinkKvmConfig::default(),
                topology: topo,
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(hub_backend.clone()),
        )
        .unwrap();

        let w11 = start_client_with_backend(
            KvmSettings {
                role: LinkRole::Client,
                listen_addr: String::new(),
                hub_addr: addr.clone(),
                key_path: key_path.clone(),
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                kvm: LinkKvmConfig::default(),
                topology: LinkTopologyConfig::default(),
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(w11_backend.clone()),
        )
        .unwrap();

        let mut mbp = start_client_with_backend(
            KvmSettings {
                role: LinkRole::Client,
                listen_addr: String::new(),
                hub_addr: addr,
                key_path,
                device_id: "mbp".into(),
                device_name: "sean-mac".into(),
                kvm: LinkKvmConfig::default(),
                topology: LinkTopologyConfig::default(),
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(mbp_backend.clone()),
        )
        .unwrap();

        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().peers.len() == 2
                && !w11.status().peers.is_empty()
                && !mbp.status().peers.is_empty()
        }));
        assert!(!hub_backend.barriers().is_empty());

        // Cross Hub bottom edge -> enter w11.
        hub_backend.emit(CaptureEvent::EdgeCrossed {
            capture_id: 1,
            edge: Edge::Bottom,
            norm_pos_q16: 32768,
            lock_state: 0,
        });
        hub_backend.emit(CaptureEvent::PointerMotionRel {
            dx_fp16: f64_to_fp16(10.0),
            dy_fp16: f64_to_fp16(-4.0),
        });
        hub_backend.emit(CaptureEvent::KeyEvent {
            usage_page: USAGE_PAGE_KEYBOARD,
            usage: 0x04, // A
            pressed: true,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            w11_backend
                .ops()
                .contains(&EmulatedOp::Key(USAGE_PAGE_KEYBOARD, 0x04, true))
        }));

        // Cross w11 right edge -> hop directly to mbp, releasing keys on w11.
        w11_backend.emit(EmulateEvent::LeaveRequested {
            exit_edge: Edge::Right,
            norm_pos_q16: 16384,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().active_device == "mbp"
                && w11_backend.ops().contains(&EmulatedOp::ReleaseAll)
                && w11_backend.ops().contains(&EmulatedOp::Leave)
        }));

        // Send Left Ctrl -> mbp receives remapped Left Super!
        hub_backend.emit(CaptureEvent::KeyEvent {
            usage_page: USAGE_PAGE_KEYBOARD,
            usage: HID_KEY_LEFT_CTRL,
            pressed: true,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            mbp_backend.ops().contains(&EmulatedOp::Key(
                USAGE_PAGE_KEYBOARD,
                HID_KEY_LEFT_SUPER,
                true,
            ))
        }));

        // Disconnect mbp while active -> Hub immediately releases local capture!
        mbp.stop();
        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().active_device == "u26" && hub_backend.last_release().is_some()
        }));
    }

    #[test]
    fn peer_reconnect_while_active_releases_hub_capture_instead_of_limbo() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("link.key");
        write_key(&key_path, &generate_key()).unwrap();
        let addr = format!("127.0.0.1:{}", free_port());

        let hub_display = vec![DisplayRect {
            name: "HDMI-A-1".into(),
            x: 0,
            y: 0,
            width: 2048,
            height: 1152,
            scale_pct: 100,
            primary: true,
        }];
        let client_display = vec![DisplayRect {
            name: "DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 2880,
            height: 1800,
            scale_pct: 200,
            primary: true,
        }];

        let hub_backend = FakeCaptureBackend::new(hub_display);
        let w11_first_backend = FakeEmulateBackend::new(client_display.clone());
        let w11_second_backend = FakeEmulateBackend::new(client_display);

        let topo = LinkTopologyConfig {
            hub_cell: GridCell::new(2, 2),
            peers: vec![LinkPeerConfig {
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                cell: GridCell::new(2, 3),
                ..Default::default()
            }],
        };

        let hub = start_hub_with_backend(
            KvmSettings {
                role: LinkRole::Hub,
                listen_addr: addr.clone(),
                hub_addr: String::new(),
                key_path: key_path.clone(),
                device_id: "u26".into(),
                device_name: "sean-ubuntu".into(),
                kvm: LinkKvmConfig::default(),
                topology: topo,
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(hub_backend.clone()),
        )
        .unwrap();

        let _w11_first = start_client_with_backend(
            KvmSettings {
                role: LinkRole::Client,
                listen_addr: String::new(),
                hub_addr: addr.clone(),
                key_path: key_path.clone(),
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                kvm: LinkKvmConfig::default(),
                topology: LinkTopologyConfig::default(),
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(w11_first_backend.clone()),
        )
        .unwrap();

        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().peers.len() == 1
        }));

        // Enter w11 on its first connection.
        hub_backend.emit(CaptureEvent::EdgeCrossed {
            capture_id: 1,
            edge: Edge::Bottom,
            norm_pos_q16: 32768,
            lock_state: 0,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().active_device == "w11"
                && w11_first_backend
                    .ops()
                    .iter()
                    .any(|op| matches!(op, EmulatedOp::Enter(..)))
        }));

        // A second w11 connection arrives (simulating fast reconnect before old
        // TCP silence timeout expires). Hub must immediately release local
        // capture back to u26 instead of trapping the mouse in limbo!
        let _w11_second = start_client_with_backend(
            KvmSettings {
                role: LinkRole::Client,
                listen_addr: String::new(),
                hub_addr: addr,
                key_path,
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                kvm: LinkKvmConfig::default(),
                topology: LinkTopologyConfig::default(),
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(w11_second_backend.clone()),
        )
        .unwrap();

        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().active_device == "u26" && !hub_backend.is_captured()
        }));

        // Crossing again enters the new w11 connection cleanly.
        hub_backend.emit(CaptureEvent::EdgeCrossed {
            capture_id: 2,
            edge: Edge::Bottom,
            norm_pos_q16: 32768,
            lock_state: 0,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().active_device == "w11"
                && w11_second_backend
                    .ops()
                    .iter()
                    .any(|op| matches!(op, EmulatedOp::Enter(..)))
        }));
    }

    #[test]
    fn failed_begin_capture_rolls_back_switch_to_without_poisoning_router() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("link.key");
        write_key(&key_path, &generate_key()).unwrap();
        let addr = format!("127.0.0.1:{}", free_port());

        let display = vec![DisplayRect {
            name: "HDMI-A-1".into(),
            x: 0,
            y: 0,
            width: 2048,
            height: 1152,
            scale_pct: 100,
            primary: true,
        }];
        let hub_backend = FakeCaptureBackend::new(display.clone());
        hub_backend.set_fail_begin_capture(true);
        let w11_backend = FakeEmulateBackend::new(display);

        let topo = LinkTopologyConfig {
            hub_cell: GridCell::new(2, 2),
            peers: vec![LinkPeerConfig {
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                cell: GridCell::new(2, 3),
                ..Default::default()
            }],
        };

        let hub = start_hub_with_backend(
            KvmSettings {
                role: LinkRole::Hub,
                listen_addr: addr.clone(),
                hub_addr: String::new(),
                key_path: key_path.clone(),
                device_id: "u26".into(),
                device_name: "sean-ubuntu".into(),
                kvm: LinkKvmConfig::default(),
                topology: topo,
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(hub_backend.clone()),
        )
        .unwrap();

        let _w11 = start_client_with_backend(
            KvmSettings {
                role: LinkRole::Client,
                listen_addr: String::new(),
                hub_addr: addr,
                key_path,
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                kvm: LinkKvmConfig::default(),
                topology: LinkTopologyConfig::default(),
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(w11_backend.clone()),
        )
        .unwrap();

        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().peers.len() == 1
        }));

        // Explicit switch_to fails cleanly (as on Wayland) and leaves active_device == u26.
        assert!(hub.switch_to("w11".into()).is_err());
        assert_eq!(hub.status().active_device, "u26");

        // Edge crossing still works right afterward (not deadlocked!).
        hub_backend.emit(CaptureEvent::EdgeCrossed {
            capture_id: 1,
            edge: Edge::Bottom,
            norm_pos_q16: 32768,
            lock_state: 0,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            hub.status().active_device == "w11"
                && w11_backend
                    .ops()
                    .iter()
                    .any(|op| matches!(op, EmulatedOp::Enter(..)))
        }));
    }

    #[test]
    fn client_key_repeat_fires_for_held_keys_and_stops_on_release_or_hub_repeat() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("link.key");
        write_key(&key_path, &generate_key()).unwrap();
        let addr = format!("127.0.0.1:{}", free_port());

        let display = vec![DisplayRect {
            name: "DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_pct: 100,
            primary: true,
        }];
        let hub_backend = FakeCaptureBackend::new(display.clone());
        let w11_backend = FakeEmulateBackend::new(display);
        w11_backend
            .set_client_key_repeat(Some((Duration::from_millis(40), Duration::from_millis(20))));

        let topo = LinkTopologyConfig {
            hub_cell: GridCell::new(2, 2),
            peers: vec![LinkPeerConfig {
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                cell: GridCell::new(2, 3),
                ..Default::default()
            }],
        };

        let _hub = start_hub_with_backend(
            KvmSettings {
                role: LinkRole::Hub,
                listen_addr: addr.clone(),
                hub_addr: String::new(),
                key_path: key_path.clone(),
                device_id: "u26".into(),
                device_name: "sean-ubuntu".into(),
                kvm: LinkKvmConfig::default(),
                topology: topo,
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(hub_backend.clone()),
        )
        .unwrap();

        let _w11 = start_client_with_backend(
            KvmSettings {
                role: LinkRole::Client,
                listen_addr: String::new(),
                hub_addr: addr,
                key_path,
                device_id: "w11".into(),
                device_name: "sean-win".into(),
                kvm: LinkKvmConfig::default(),
                topology: LinkTopologyConfig::default(),
                peer_resolver: None,
                silence_timeout: KVM_SILENCE_TIMEOUT,
            },
            Box::new(w11_backend.clone()),
        )
        .unwrap();

        assert!(wait_until(Duration::from_secs(5), || {
            _hub.status().peers.len() == 1
        }));

        hub_backend.emit(CaptureEvent::EdgeCrossed {
            capture_id: 1,
            edge: Edge::Bottom,
            norm_pos_q16: 32768,
            lock_state: 0,
        });
        assert!(wait_until(Duration::from_secs(5), || {
            w11_backend
                .ops()
                .iter()
                .any(|op| matches!(op, EmulatedOp::Enter(..)))
        }));

        // Hold Backspace (0x2A) with a single Press (as on Wayland libei):
        // client must synthesize multiple repeats until Release arrives.
        hub_backend.emit(CaptureEvent::KeyEvent {
            usage_page: USAGE_PAGE_KEYBOARD,
            usage: 0x2A,
            pressed: true,
        });
        assert!(wait_until(Duration::from_secs(2), || {
            w11_backend
                .ops()
                .iter()
                .filter(|op| **op == EmulatedOp::Key(USAGE_PAGE_KEYBOARD, 0x2A, true))
                .count()
                >= 3
        }));
        hub_backend.emit(CaptureEvent::KeyEvent {
            usage_page: USAGE_PAGE_KEYBOARD,
            usage: 0x2A,
            pressed: false,
        });
        assert!(wait_until(Duration::from_secs(2), || {
            w11_backend
                .ops()
                .contains(&EmulatedOp::Key(USAGE_PAGE_KEYBOARD, 0x2A, false))
        }));
        let count_after_release = w11_backend
            .ops()
            .iter()
            .filter(|op| **op == EmulatedOp::Key(USAGE_PAGE_KEYBOARD, 0x2A, true))
            .count();
        thread::sleep(Duration::from_millis(80));
        let count_later = w11_backend
            .ops()
            .iter()
            .filter(|op| **op == EmulatedOp::Key(USAGE_PAGE_KEYBOARD, 0x2A, true))
            .count();
        assert_eq!(count_after_release, count_later);

        // Modifiers must never auto-repeat.
        hub_backend.emit(CaptureEvent::KeyEvent {
            usage_page: USAGE_PAGE_KEYBOARD,
            usage: HID_KEY_LEFT_CTRL,
            pressed: true,
        });
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            w11_backend
                .ops()
                .iter()
                .filter(|op| **op == EmulatedOp::Key(USAGE_PAGE_KEYBOARD, HID_KEY_LEFT_CTRL, true))
                .count(),
            1
        );
        hub_backend.emit(CaptureEvent::KeyEvent {
            usage_page: USAGE_PAGE_KEYBOARD,
            usage: HID_KEY_LEFT_CTRL,
            pressed: false,
        });
    }
}
