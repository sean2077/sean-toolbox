//! Star-hub multi-peer clipboard bridge service.
//!
//! One worker thread owns all state and blocks on a single event channel:
//! local clipboard changes, frames from connected peers, paste requests from
//! the backend and a one-second timer. Each connection has a reader thread
//! (blocking reads) and a writer thread (draining a bounded queue), so nothing
//! polls the network.
//!
//! In `Role::Hub`, the hub accepts multiple authenticated clients (keyed by
//! `device_id`), fans out local copies to all clipboard-enabled clients, and
//! relays any client's text/HTML/image copy or `FileOffer` to the local
//! clipboard and all other clipboard-enabled clients. On-demand file fetches
//! from one client for another client's `FileOffer` are relayed through the
//! hub (streaming live chunks or serving from the hub's receive cache).

use crate::backend::{
    Backend, BackendEvent, FetchError, FetchRequest, FetchResult, Fetcher, PASTE_WAIT,
};
use crate::crypto::{self, Session};
use crate::frame::{CHUNK_BYTES, Frame, FrameError};
use crate::model::{
    BlobMeta, ClipboardContent, DEFAULT_MAX_TRANSFER_BYTES, MAX_HTML_BYTES, MAX_IMAGE_BYTES,
    MAX_TEXT_BYTES, Manifest, blob_meta, bytes_hash,
};
use crate::notify::{Notifier, desktop_notifier};
use crate::protocol::{BlobKind, Message, PROTO_VERSION, validate_transfer_id};
use crate::remote_session::SuspendSettings;
use crate::sync::LoopGuard;
use crate::transfer::{
    self, CACHE_MAX_AGE, CACHE_MAX_BYTES, FileSink, cache_root, cleanup_cache, clear_cache,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{ErrorKind, Read},
    net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use toolbox_link_net::{sanitize_device_id, validate_device_id};

pub const HEARTBEAT: Duration = Duration::from_secs(15);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(1);
const IDLE_POLL: Duration = Duration::from_millis(200);
const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);
const OUTBOUND_FRAMES: usize = 64;
const MAX_CONTROL_FRAMES: usize = 256;
const MAX_PENDING_HANDSHAKES: usize = 8;

/// Optional fallback resolver used in `Role::Client` when `peer` is empty or
/// unreachable (for example, LAN UDP discovery).
pub type PeerResolver = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Hub,
    Client,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Client => "client",
        }
    }
}

#[derive(Clone)]
pub struct Settings {
    pub role: Role,
    pub listen: String,
    pub peer: String,
    pub max_transfer_bytes: u64,
    pub key_path: PathBuf,
    pub cache_dir: PathBuf,
    pub device_id: String,
    pub host_name: String,
    /// `device_id`s whose clipboard sync is disabled on this Hub.
    pub disabled_peers: HashSet<String>,
    /// Optional dynamic address resolver (e.g. LAN discovery) for Client mode.
    pub peer_resolver: Option<PeerResolver>,
    /// Pause the bridge while another clipboard synchronizer is controlling
    /// this desktop. The library default is off; the application enables it.
    pub suspend: SuspendSettings,
    /// Close the connection when nothing arrives for this long. Both sides
    /// send a ping every [`HEARTBEAT`], so a live peer is never silent.
    pub silence_timeout: Duration,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("role", &self.role)
            .field("listen", &self.listen)
            .field("peer", &self.peer)
            .field("max_transfer_bytes", &self.max_transfer_bytes)
            .field("key_path", &self.key_path)
            .field("cache_dir", &self.cache_dir)
            .field("device_id", &self.device_id)
            .field("host_name", &self.host_name)
            .field("disabled_peers", &self.disabled_peers)
            .field("has_peer_resolver", &self.peer_resolver.is_some())
            .field("suspend", &self.suspend)
            .field("silence_timeout", &self.silence_timeout)
            .finish()
    }
}

impl Settings {
    pub fn with_defaults(
        role: Role,
        listen: impl Into<String>,
        peer: impl Into<String>,
        key_path: PathBuf,
        cache_dir: PathBuf,
        host_name: impl Into<String>,
    ) -> Self {
        let host_name = host_name.into();
        let device_id = sanitize_device_id(&host_name);
        Self {
            role,
            listen: listen.into(),
            peer: peer.into(),
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
            key_path,
            cache_dir,
            device_id,
            host_name,
            disabled_peers: HashSet::new(),
            peer_resolver: None,
            suspend: SuspendSettings::default(),
            silence_timeout: Duration::from_secs(45),
        }
    }
}

/// A running file transfer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub receiving: bool,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Status {
    pub enabled: bool,
    pub role: String,
    pub connected: bool,
    pub peer: String,
    pub connected_peers: Vec<String>,
    pub last_sent: Option<String>,
    pub last_received: Option<String>,
    pub sent_count: u64,
    pub received_count: u64,
    pub transfer: Option<Transfer>,
    pub cache_bytes: u64,
    pub last_error: Option<String>,
    /// The bridge is paused: nothing is read from or written to the local
    /// clipboard, and peer content is discarded.
    pub suspended: bool,
    /// `manual` or the detected remote-control process name.
    pub suspended_by: Option<String>,
}

/// Cloneable lightweight handle to suppress broadcasting specific local
/// clipboard payloads (such as sensitive or local-only memos) to peers.
#[derive(Clone)]
pub struct Suppressor {
    events: Sender<Event>,
}

impl Suppressor {
    pub fn suppress_local_content(&self, content: ClipboardContent) {
        let (ack, applied) = mpsc::channel();
        if self.events.send(Event::SuppressLocal(content, ack)).is_ok() {
            let _ = applied.recv_timeout(Duration::from_millis(250));
        }
    }
}

pub struct Handle {
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    need_link: Arc<(Mutex<bool>, Condvar)>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    events: Sender<Event>,
    thread: Option<thread::JoinHandle<()>>,
    aux_threads: Vec<thread::JoinHandle<()>>,
}

impl Handle {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Remove received files, except a transfer that is still running.
    pub fn clear_cache(&self) {
        let _ = self.events.send(Event::ClearCache);
    }

    /// Update the set of `device_id`s whose clipboard sync is disabled on this Hub.
    pub fn set_disabled_peers(&self, disabled: HashSet<String>) {
        let _ = self.events.send(Event::SetDisabledPeers(disabled));
    }

    /// Pause or resume synchronizing with peers. Pausing discards the
    /// current debounce state so a resume never replays what was copied while
    /// another clipboard synchronizer owned the selection.
    pub fn set_manual_suspend(&self, paused: bool) {
        let (ack, applied) = mpsc::channel();
        if self.events.send(Event::ManualSuspend(paused, ack)).is_ok() {
            let _ = applied.recv_timeout(Duration::from_millis(250));
        }
    }

    /// Suppress forwarding the specified local clipboard content to remote
    /// peers for a short window (used for sensitive or local-only memos).
    pub fn suppress_local_content(&self, content: ClipboardContent) {
        self.suppressor().suppress_local_content(content);
    }

    pub fn suppressor(&self) -> Suppressor {
        Suppressor {
            events: self.events.clone(),
        }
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
        let _ = self.events.send(Event::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        for thread in self.aux_threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the platform backend. Returns an error when the key or backend is
/// unavailable; the host keeps running and reports the warning.
pub fn start(settings: Settings) -> Result<Handle, String> {
    let backend = crate::platform::backend()?;
    start_with_notifier(settings, backend, desktop_notifier())
}

pub fn start_with_backend(settings: Settings, backend: Box<dyn Backend>) -> Result<Handle, String> {
    start_with_notifier(settings, backend, desktop_notifier())
}

pub fn start_with_notifier(
    settings: Settings,
    mut backend: Box<dyn Backend>,
    notifier: Arc<dyn Notifier>,
) -> Result<Handle, String> {
    validate_device_id(&settings.device_id)?;
    let key = crypto::read_key(&settings.key_path).map_err(|error| format!("link key: {error}"))?;
    let listener = match settings.role {
        Role::Hub => Some(
            TcpListener::bind(&settings.listen)
                .map_err(|error| format!("cannot listen on {}: {error}", settings.listen))?,
        ),
        Role::Client => None,
    };
    let initial_remote = crate::remote_session::detect_now(&settings.suspend);
    let status = Arc::new(Mutex::new(Status {
        enabled: true,
        role: settings.role.as_str().into(),
        peer: match settings.role {
            Role::Client => settings.peer.clone(),
            Role::Hub => settings.listen.clone(),
        },
        suspended: initial_remote.is_some(),
        suspended_by: initial_remote.clone(),
        ..Default::default()
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let need_link = Arc::new((Mutex::new(true), Condvar::new()));
    let active_streams = Arc::new(Mutex::new(HashMap::new()));
    let (events, inbox) = mpsc::channel();
    let mut aux_threads = Vec::new();

    let (backend_tx, backend_rx) = mpsc::channel();
    backend.watch(backend_tx)?;
    let forward = events.clone();
    thread::spawn(move || {
        while let Ok(event) = backend_rx.recv() {
            if forward.send(Event::Backend(event)).is_err() {
                break;
            }
        }
    });

    if settings.suspend.auto {
        let remote_events = events.clone();
        let remote_stop = stop.clone();
        if let Some(handle) = crate::remote_session::watch_stoppable(
            settings.suspend.clone(),
            remote_stop,
            stop_signal.clone(),
            move |session| {
                let _ = remote_events.send(Event::RemoteSession(session));
            },
        ) {
            aux_threads.push(handle);
        }
    }

    match listener {
        Some(listener) => {
            let (events, stop, stop_signal, status) = (
                events.clone(),
                stop.clone(),
                stop_signal.clone(),
                status.clone(),
            );
            aux_threads.push(thread::spawn(move || {
                accept_loop(listener, key, events, stop, stop_signal, status);
            }));
        }
        None => {
            let (events, stop, stop_signal, status) = (
                events.clone(),
                stop.clone(),
                stop_signal.clone(),
                status.clone(),
            );
            let (peer, resolver, need_link) = (
                settings.peer.clone(),
                settings.peer_resolver.clone(),
                need_link.clone(),
            );
            thread::spawn(move || {
                connect_loop(
                    peer,
                    resolver,
                    key,
                    events,
                    stop,
                    stop_signal,
                    status,
                    need_link,
                );
            });
        }
    }

    let fetch_events = events.clone();
    let fetcher = Fetcher::new(move |request| fetch_events.send(Event::Fetch(request)).is_ok());
    let worker = Worker {
        settings,
        backend,
        fetcher,
        notifier,
        status: status.clone(),
        events: events.clone(),
        need_link: need_link.clone(),
        active_streams: active_streams.clone(),
        guard: LoopGuard::new(),
        connections: HashMap::new(),
        next_connection: 0,
        push_seq: Arc::new(AtomicU64::new(0)),
        incoming: HashMap::new(),
        remote_files: None,
        local_files: None,
        send_jobs: HashMap::new(),
        suspend: SuspendState {
            remote: initial_remote,
            ..Default::default()
        },
        last_cleanup: Instant::now(),
    };
    let thread = thread::spawn(move || worker.run(inbox));
    Ok(Handle {
        status,
        stop,
        stop_signal,
        need_link,
        active_streams,
        events,
        thread: Some(thread),
        aux_threads,
    })
}

pub fn default_cache_dir() -> PathBuf {
    cache_root()
}

enum SendOutcome {
    Completed,
    Cancelled,
    Failed(String),
}

enum Event {
    Backend(BackendEvent),
    Fetch(FetchRequest),
    Connected {
        stream: TcpStream,
        session: Session,
        peer_hello: Option<(String, String)>,
    },
    Frame(u64, Frame),
    Closed(u64, String),
    SendDone(u64, String, SendOutcome),
    RemoteSession(Option<String>),
    ManualSuspend(bool, Sender<()>),
    SetDisabledPeers(HashSet<String>),
    SuppressLocal(ClipboardContent, Sender<()>),
    ClearCache,
    Stop,
}

// ---------------------------------------------------------------------------
// Connections

fn handshake(
    stream: TcpStream,
    initiator: bool,
    key: &[u8; crypto::KEY_BYTES],
) -> Result<(TcpStream, Session), String> {
    crypto::handshake_with_deadline(stream, initiator, key, Instant::now() + HANDSHAKE_TIMEOUT)
}

fn wait_stop(stop_signal: &(Mutex<bool>, Condvar), duration: Duration) {
    let (lock, cvar) = stop_signal;
    let guard = lock.lock().unwrap();
    if *guard {
        return;
    }
    let _ = cvar.wait_timeout(guard, duration).unwrap();
}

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
            Err(observed) => current = observed,
        }
    }
    None
}

/// Complete the responder Noise handshake AND verify the initiator's first
/// transport-encrypted `Message::Hello` before admitting the peer.
///
/// In `Noise_NNpsk0`, Message 1 depends only on `(psk, e_i)`, so a passive
/// observer could replay Message 1 and make `Session::responder` succeed.
/// Requiring a valid `ee`-encrypted `Hello` proves the peer possesses `e_i`'s
/// private key and prevents unauthenticated replay eviction.
fn responder_handshake(
    stream: TcpStream,
    key: &[u8; crypto::KEY_BYTES],
) -> Result<(TcpStream, Session, String, String), String> {
    responder_handshake_with_deadline(stream, key, Instant::now() + HANDSHAKE_TIMEOUT)
}

fn responder_handshake_with_deadline(
    stream: TcpStream,
    key: &[u8; crypto::KEY_BYTES],
    deadline: Instant,
) -> Result<(TcpStream, Session, String, String), String> {
    let (mut stream, session) = crypto::handshake_with_deadline(stream, false, key, deadline)?;
    let session = Mutex::new(session);
    let frame = read_frame_deadline(&mut stream, &session, deadline)?;
    let message = Message::from_frame(&frame).map_err(|error| error.to_string())?;
    let (device_id, host_name) = match message {
        Message::Hello {
            proto_version,
            device_id,
            host_name,
        } => {
            if proto_version != PROTO_VERSION {
                return Err(format!(
                    "the other PC runs protocol {proto_version}, this one {PROTO_VERSION}; update both"
                ));
            }
            validate_device_id(&device_id)?;
            (device_id, host_name)
        }
        _ => return Err("peer did not start with Hello".into()),
    };
    Ok((stream, session.into_inner().unwrap(), device_id, host_name))
}

fn accept_loop(
    listener: TcpListener,
    key: [u8; crypto::KEY_BYTES],
    events: Sender<Event>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    status: Arc<Mutex<Status>>,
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
                let (events, stop, status) = (events.clone(), stop.clone(), status.clone());
                thread::spawn(move || {
                    let _guard = guard;
                    let _ = stream.set_nonblocking(false);
                    match responder_handshake(stream, &key) {
                        Ok((stream, session, device_id, host_name)) => {
                            if !stop.load(Ordering::Acquire) {
                                let _ = events.send(Event::Connected {
                                    stream,
                                    session,
                                    peer_hello: Some((device_id, host_name)),
                                });
                            }
                        }
                        Err(error) => {
                            set_status(&status, |status| {
                                if !status.connected {
                                    status.last_error = Some(error);
                                }
                            });
                        }
                    }
                });
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                wait_stop(&stop_signal, IDLE_POLL);
            }
            Err(error) => {
                set_status(&status, |status| {
                    status.last_error = Some(format!("accept: {error}"));
                });
                wait_stop(&stop_signal, Duration::from_secs(1));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn connect_loop(
    peer: String,
    resolver: Option<PeerResolver>,
    key: [u8; crypto::KEY_BYTES],
    events: Sender<Event>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    status: Arc<Mutex<Status>>,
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
        let target = if !peer.trim().is_empty() {
            match dial(&peer, &key) {
                Ok(connected) => Ok(connected),
                Err(primary_err) => {
                    if let Some(resolved) = resolver
                        .as_ref()
                        .and_then(|r| r())
                        .filter(|addr| addr != &peer)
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
                if events
                    .send(Event::Connected {
                        stream,
                        session,
                        peer_hello: None,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Err(error) => {
                set_status(&status, |status| {
                    status.connected = false;
                    status.last_error = Some(error);
                });
                wait_stop(&stop_signal, backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
}

fn dial(peer: &str, key: &[u8; crypto::KEY_BYTES]) -> Result<(TcpStream, Session), String> {
    let addresses = peer
        .to_socket_addrs()
        .map_err(|error| format!("invalid peer {peer}: {error}"))?;
    let mut last = format!("no address for {peer}");
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return handshake(stream, true, key),
            Err(error) => last = format!("connect {address}: {error}"),
        }
    }
    Err(last)
}

struct QueueState {
    frames: VecDeque<Frame>,
    closed: bool,
}

struct OutboundQueue {
    state: Mutex<QueueState>,
    space: Condvar,
    ready: Condvar,
}

impl OutboundQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                frames: VecDeque::with_capacity(OUTBOUND_FRAMES),
                closed: false,
            }),
            space: Condvar::new(),
            ready: Condvar::new(),
        }
    }

    fn push_control(&self, frame: Frame) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err("connection closed".into());
        }
        if state.frames.len() >= MAX_CONTROL_FRAMES {
            return Err("outbound queue stalled".into());
        }
        state.frames.push_back(frame);
        self.ready.notify_one();
        Ok(())
    }

    fn push_data(&self, frame: Frame, cancelled: impl Fn() -> bool) -> Result<bool, String> {
        let mut state = self.state.lock().unwrap();
        while !state.closed && !cancelled() && state.frames.len() >= OUTBOUND_FRAMES {
            state = self.space.wait(state).unwrap();
        }
        if state.closed {
            return Err("connection closed".into());
        }
        if cancelled() {
            return Ok(false);
        }
        state.frames.push_back(frame);
        self.ready.notify_one();
        Ok(true)
    }

    fn pop(&self) -> Option<Frame> {
        let mut state = self.state.lock().unwrap();
        while state.frames.is_empty() && !state.closed {
            state = self.ready.wait(state).unwrap();
        }
        let frame = state.frames.pop_front()?;
        self.space.notify_one();
        Some(frame)
    }

    fn wake_senders(&self) {
        let _guard = self.state.lock().unwrap();
        self.space.notify_all();
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.frames.clear();
        self.space.notify_all();
        self.ready.notify_all();
    }
}

struct Connection {
    id: u64,
    stream: TcpStream,
    outbound: Arc<OutboundQueue>,
    hello: bool,
    device_id: Option<String>,
    host_name: Option<String>,
    remote_addr: Option<String>,
    last_ping: Instant,
}

impl Connection {
    fn open(
        id: u64,
        stream: TcpStream,
        session: Session,
        silence: Duration,
        events: Sender<Event>,
        peer_hello: Option<(String, String)>,
    ) -> Result<Self, String> {
        stream
            .set_read_timeout(Some(silence))
            .map_err(|error| error.to_string())?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let remote_addr = stream.peer_addr().map(|addr| addr.to_string()).ok();
        let session = Arc::new(Mutex::new(session));
        let outbound = Arc::new(OutboundQueue::new());

        let mut writer = stream.try_clone().map_err(|error| error.to_string())?;
        let (write_session, write_events, write_queue) =
            (session.clone(), events.clone(), outbound.clone());
        thread::spawn(move || {
            while let Some(frame) = write_queue.pop() {
                if let Err(error) = write_frame(&mut writer, &write_session, &frame) {
                    write_queue.close();
                    let _ = writer.shutdown(Shutdown::Both);
                    let _ = write_events.send(Event::Closed(id, error));
                    return;
                }
            }
        });

        let mut reader = stream.try_clone().map_err(|error| error.to_string())?;
        thread::spawn(move || {
            loop {
                match read_frame(&mut reader, &session) {
                    Ok(frame) => {
                        if events.send(Event::Frame(id, frame)).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        let _ = events.send(Event::Closed(id, error));
                        return;
                    }
                }
            }
        });

        let (hello, device_id, host_name) = match peer_hello {
            Some((id, host)) => (true, Some(id), Some(host)),
            None => (false, None, None),
        };
        Ok(Self {
            id,
            stream,
            outbound,
            hello,
            device_id,
            host_name,
            remote_addr,
            last_ping: Instant::now(),
        })
    }

    fn send(&self, message: &Message) -> Result<(), String> {
        let frame = message.frame().map_err(|error| error.to_string())?;
        self.send_frame(frame)
    }

    fn send_frame(&self, frame: Frame) -> Result<(), String> {
        self.outbound.push_control(frame)
    }

    fn close(&self) {
        self.outbound.close();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn write_frame(
    stream: &mut TcpStream,
    session: &Mutex<Session>,
    frame: &Frame,
) -> Result<(), String> {
    let plain = frame.encode().map_err(|error| error.to_string())?;
    crypto::write_packet(stream, session, &plain)
}

fn read_frame_deadline(
    stream: &mut TcpStream,
    session: &Mutex<Session>,
    deadline: Instant,
) -> Result<Frame, String> {
    let plain = crypto::read_packet_deadline(stream, session, deadline)?;
    Frame::decode(&plain).map_err(|error| error.to_string())
}

fn read_frame(stream: &mut TcpStream, session: &Mutex<Session>) -> Result<Frame, String> {
    let plain = crypto::read_packet(stream, session)?;
    Frame::decode(&plain).map_err(|error| error.to_string())
}

// ---------------------------------------------------------------------------
// Worker state

struct Incoming {
    id: String,
    parts: HashMap<BlobKind, (BlobMeta, Vec<u8>, bool)>,
}

enum FileState {
    Idle,
    Receiving {
        sink: FileSink,
        done: u64,
        started: Instant,
        last_activity: Instant,
        announced: bool,
    },
    Ready {
        dir: PathBuf,
        paths: Vec<PathBuf>,
    },
}

/// Files announced by a peer (`origin_conn`) and offered on the local clipboard.
/// In Hub mode, other clients may also fetch these files through the Hub.
struct RemoteFiles {
    id: String,
    origin_conn: u64,
    manifest: Manifest,
    state: FileState,
    waiters: Vec<Sender<FetchResult>>,
    /// Other clients receiving live forwarded chunks as they arrive from `origin_conn`.
    relay_live: HashSet<u64>,
    /// Other clients that requested after chunk 0 started; served from cache once `Ready`.
    relay_after_ready: HashSet<u64>,
}

struct LocalFiles {
    id: String,
    manifest: Manifest,
    roots: HashMap<String, PathBuf>,
}

struct SendJob {
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct SuspendState {
    manual: bool,
    remote: Option<String>,
    last_reason: Option<String>,
    resume_at: Option<Instant>,
}

impl SuspendState {
    fn active(&self) -> bool {
        self.manual || self.remote.is_some() || self.resume_at.is_some()
    }

    fn reason(&self) -> Option<&str> {
        if self.manual {
            Some("manual")
        } else {
            self.remote.as_deref().or(self.last_reason.as_deref())
        }
    }
}

struct Worker {
    settings: Settings,
    backend: Box<dyn Backend>,
    fetcher: Fetcher,
    notifier: Arc<dyn Notifier>,
    status: Arc<Mutex<Status>>,
    events: Sender<Event>,
    need_link: Arc<(Mutex<bool>, Condvar)>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    guard: LoopGuard,
    connections: HashMap<u64, Connection>,
    next_connection: u64,
    push_seq: Arc<AtomicU64>,
    incoming: HashMap<u64, Incoming>,
    remote_files: Option<RemoteFiles>,
    local_files: Option<LocalFiles>,
    send_jobs: HashMap<(u64, String), SendJob>,
    suspend: SuspendState,
    last_cleanup: Instant,
}

impl Worker {
    fn run(mut self, inbox: Receiver<Event>) {
        self.cleanup();
        loop {
            let wait = self.guard.next_deadline().map_or(TICK, |deadline| {
                deadline.saturating_duration_since(Instant::now()).min(TICK)
            });
            match inbox.recv_timeout(wait) {
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(event) => self.handle(event),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.timers();
        }
        for (_, connection) in self.connections.drain() {
            connection.close();
        }
        self.active_streams.lock().unwrap().clear();
        self.cancel_push();
        self.cancel_all_send_jobs();
        self.drop_remote_files("clipboard service stopped");
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Backend(BackendEvent::Changed) => self.local_change(),
            Event::Backend(BackendEvent::WriteFailed) => {
                self.fail("写入剪贴板失败：剪贴板被其他程序占用".into());
            }
            Event::Backend(BackendEvent::Unavailable) => {
                self.set_error("the clipboard backend stopped".into());
            }
            Event::Fetch(request) => self.paste_request(request),
            Event::Connected {
                stream,
                session,
                peer_hello,
            } => self.connected(stream, session, peer_hello),
            Event::Frame(conn_id, frame) => {
                if self.connections.contains_key(&conn_id)
                    && let Err(error) = self.frame(conn_id, frame)
                {
                    self.disconnect(conn_id, error);
                }
            }
            Event::Closed(conn_id, error) => {
                if self.connections.contains_key(&conn_id) {
                    self.disconnect(conn_id, error);
                }
            }
            Event::SendDone(conn_id, id, result) => self.send_done(conn_id, id, result),
            Event::RemoteSession(session) => self.remote_session_changed(session),
            Event::ManualSuspend(paused, ack) => {
                self.set_manual_suspend(paused);
                let _ = ack.send(());
            }
            Event::SetDisabledPeers(disabled) => {
                self.settings.disabled_peers = disabled;
            }
            Event::SuppressLocal(content, ack) => {
                self.guard.suppress_local(&content, Instant::now());
                let _ = ack.send(());
            }
            Event::ClearCache => {
                let active = self.active_temp();
                let left = clear_cache(&self.settings.cache_dir, active.as_deref());
                if let Some(files) = &mut self.remote_files
                    && matches!(files.state, FileState::Ready { .. })
                {
                    files.state = FileState::Idle;
                }
                set_status(&self.status, |status| status.cache_bytes = left);
            }
            Event::Stop => {}
        }
    }

    fn is_peer_clipboard_allowed(&self, conn_id: u64) -> bool {
        let Some(conn) = self.connections.get(&conn_id) else {
            return false;
        };
        if !conn.hello {
            return false;
        }
        if self.settings.role == Role::Hub
            && let Some(device_id) = conn.device_id.as_deref()
            && self.settings.disabled_peers.contains(device_id)
        {
            return false;
        }
        true
    }

    fn eligible_targets(&self, exclude: Option<u64>) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .connections
            .keys()
            .copied()
            .filter(|id| Some(*id) != exclude && self.is_peer_clipboard_allowed(*id))
            .collect();
        ids.sort_unstable();
        ids
    }

    fn has_any_ready_peer(&self) -> bool {
        self.connections
            .keys()
            .any(|id| self.is_peer_clipboard_allowed(*id))
    }

    fn refresh_connection_status(&self) {
        let mut peers: Vec<String> = self
            .connections
            .values()
            .filter(|c| c.hello)
            .map(|c| {
                c.device_id
                    .clone()
                    .or_else(|| c.host_name.clone())
                    .or_else(|| c.remote_addr.clone())
                    .unwrap_or_else(|| "peer".into())
            })
            .collect();
        peers.sort();
        peers.dedup();
        let connected = !peers.is_empty();
        let peer_display = if connected {
            peers.join(", ")
        } else {
            match self.settings.role {
                Role::Hub => self.settings.listen.clone(),
                Role::Client => self.settings.peer.clone(),
            }
        };
        set_status(&self.status, |status| {
            status.connected = connected;
            status.connected_peers = peers;
            status.peer = peer_display;
            if connected {
                status.last_error = None;
            }
        });
    }

    fn timers(&mut self) {
        let now = Instant::now();
        for connection in self.connections.values_mut() {
            if connection.hello && now.duration_since(connection.last_ping) >= HEARTBEAT {
                connection.last_ping = now;
                let _ = connection.send(&Message::Ping);
            }
        }
        if self
            .suspend
            .resume_at
            .is_some_and(|resume_at| now >= resume_at)
            && !self.suspend.manual
        {
            self.suspend.remote = None;
            self.suspend.resume_at = None;
            self.resume_sync();
        }
        if !self.suspend.active()
            && let Some((content, _)) = self.guard.ready(now)
        {
            self.publish(content);
        }
        let mut timed_out_receive = None;
        if let Some(files) = &mut self.remote_files
            && let FileState::Receiving {
                started,
                last_activity,
                announced,
                ..
            } = &mut files.state
        {
            if now.duration_since(*last_activity) >= self.settings.silence_timeout {
                timed_out_receive = Some((files.origin_conn, files.id.clone()));
            } else if !*announced
                && !files.waiters.is_empty()
                && now.duration_since(*started) >= PASTE_WAIT
            {
                *announced = true;
                self.notifier.notify(
                    "Sean Toolbox",
                    &format!(
                        "正在接收 {} 个文件（{}），完成后再粘贴一次",
                        files.manifest.entries.len(),
                        human_size(files.manifest.total_size)
                    ),
                );
            }
        }
        if let Some((origin_conn, id)) = timed_out_receive {
            let _ = self.send_to(origin_conn, &Message::Cancel { id: id.clone() });
            self.file_failed(&id, "file transfer timed out".into());
        }
        if now.duration_since(self.last_cleanup) >= CLEANUP_INTERVAL {
            self.cleanup();
        }
    }

    fn remote_session_changed(&mut self, session: Option<String>) {
        match session {
            Some(session) => {
                let was_active = self.suspend.active();
                self.suspend.last_reason = Some(session.clone());
                self.suspend.remote = Some(session);
                self.suspend.resume_at = None;
                if !was_active {
                    self.begin_suspend();
                }
            }
            None => {
                if self.suspend.remote.take().is_some() && !self.suspend.manual {
                    self.suspend.resume_at =
                        Some(Instant::now() + self.settings.suspend.recover_delay);
                }
            }
        }
        self.refresh_suspend_status();
    }

    fn set_manual_suspend(&mut self, paused: bool) {
        if paused {
            let was_active = self.suspend.active();
            self.suspend.manual = true;
            self.suspend.resume_at = None;
            if !was_active {
                self.begin_suspend();
            }
        } else {
            self.suspend.manual = false;
            if self.suspend.remote.is_none() && self.suspend.resume_at.is_none() {
                self.resume_sync();
            }
        }
        self.refresh_suspend_status();
    }

    fn begin_suspend(&mut self) {
        self.guard.reset();
        self.incoming.clear();
        self.cancel_push();
        self.cancel_all_send_jobs();
        self.local_files = None;
        self.drop_remote_files("clipboard sync paused");
        if let Some(reason) = self.suspend.reason() {
            eprintln!("Sean Toolbox clipboard: paused ({reason})");
        }
    }

    fn resume_sync(&mut self) {
        if self.suspend.active() {
            return;
        }
        self.suspend.last_reason = None;
        self.guard.reset();
        self.incoming.clear();
        self.local_files = None;
        self.drop_remote_files("clipboard sync resumed");
        self.refresh_suspend_status();
        eprintln!("Sean Toolbox clipboard: resumed");
    }

    fn refresh_suspend_status(&self) {
        let suspended = self.suspend.active();
        let suspended_by = self.suspend.reason().map(str::to_owned);
        set_status(&self.status, |status| {
            status.suspended = suspended;
            status.suspended_by = suspended_by;
        });
    }

    fn cleanup(&mut self) {
        self.last_cleanup = Instant::now();
        let keep = match self.remote_files.as_ref().map(|files| &files.state) {
            Some(FileState::Ready { dir, .. }) => Some(dir.clone()),
            _ => None,
        };
        let active = self.active_temp();
        let left = cleanup_cache(
            &self.settings.cache_dir,
            CACHE_MAX_BYTES,
            CACHE_MAX_AGE,
            keep.as_deref(),
            active.as_deref(),
        );
        if let Some(files) = &mut self.remote_files
            && let FileState::Ready { paths, .. } = &files.state
            && !paths.iter().all(|path| path.exists())
        {
            files.state = FileState::Idle;
        }
        set_status(&self.status, |status| status.cache_bytes = left);
    }

    fn active_temp(&self) -> Option<PathBuf> {
        match self.remote_files.as_ref().map(|files| &files.state) {
            Some(FileState::Receiving { sink, .. }) => Some(sink.temp_dir().to_owned()),
            _ => None,
        }
    }

    fn set_error(&self, error: String) {
        set_status(&self.status, |status| status.last_error = Some(error));
    }

    fn fail(&self, error: String) {
        self.notifier
            .notify("Sean Toolbox", &format!("剪贴板同步失败：{error}"));
        self.set_error(error);
    }

    // -- connection lifecycle --------------------------------------------------

    fn request_link(&self) {
        if self.settings.role == Role::Client {
            let (lock, cvar) = &*self.need_link;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
    }

    fn cancel_push(&self) {
        self.push_seq.fetch_add(1, Ordering::AcqRel);
        for connection in self.connections.values() {
            connection.outbound.wake_senders();
        }
    }

    fn connected(
        &mut self,
        stream: TcpStream,
        session: Session,
        peer_hello: Option<(String, String)>,
    ) {
        match self.settings.role {
            Role::Client => {
                let existing: Vec<u64> = self.connections.keys().copied().collect();
                for old_id in existing {
                    self.evict_connection(old_id, "replaced by a new connection");
                }
            }
            Role::Hub => {
                if let Some((ref new_device_id, _)) = peer_hello {
                    let duplicates: Vec<u64> = self
                        .connections
                        .values()
                        .filter(|c| c.device_id.as_deref() == Some(new_device_id.as_str()))
                        .map(|c| c.id)
                        .collect();
                    for dup_id in duplicates {
                        self.evict_connection(dup_id, "replaced by a newer session");
                    }
                }
            }
        }
        self.next_connection += 1;
        let id = self.next_connection;
        let cloned_stream = stream.try_clone().ok();
        let opened = Connection::open(
            id,
            stream,
            session,
            self.settings.silence_timeout,
            self.events.clone(),
            peer_hello,
        );
        let hello = Message::Hello {
            proto_version: PROTO_VERSION,
            device_id: self.settings.device_id.clone(),
            host_name: self.settings.host_name.clone(),
        };
        match opened.and_then(|connection| connection.send(&hello).map(|()| connection)) {
            Ok(connection) => {
                if let Some(cloned) = cloned_stream {
                    self.active_streams.lock().unwrap().insert(id, cloned);
                }
                self.connections.insert(id, connection);
                self.refresh_connection_status();
            }
            Err(error) => {
                self.set_error(error);
                self.request_link();
            }
        }
    }

    fn evict_connection(&mut self, conn_id: u64, reason: &str) {
        if let Some(connection) = self.connections.remove(&conn_id) {
            connection.close();
        }
        self.active_streams.lock().unwrap().remove(&conn_id);
        self.incoming.remove(&conn_id);
        self.cancel_send_jobs_for(conn_id);
        self.connection_lost_for(conn_id, reason);
    }

    fn disconnect(&mut self, conn_id: u64, error: String) {
        self.evict_connection(conn_id, "connection lost");
        self.request_link();
        self.refresh_connection_status();
        if self.connections.is_empty() {
            self.set_error(error);
        }
    }

    fn connection_lost_for(&mut self, conn_id: u64, reason: &str) {
        let mut relay_failures = Vec::new();
        if let Some(files) = &mut self.remote_files {
            files.relay_live.remove(&conn_id);
            files.relay_after_ready.remove(&conn_id);
            if files.origin_conn == conn_id && matches!(files.state, FileState::Receiving { .. }) {
                if let FileState::Receiving { sink, .. } =
                    std::mem::replace(&mut files.state, FileState::Idle)
                {
                    sink.cancel();
                }
                for waiter in files.waiters.drain(..) {
                    let _ = waiter.send(Err(FetchError::Failed(reason.to_owned())));
                }
                let id = files.id.clone();
                for target in files
                    .relay_live
                    .drain()
                    .chain(files.relay_after_ready.drain())
                {
                    relay_failures.push((target, id.clone()));
                }
                set_status(&self.status, |status| status.transfer = None);
            }
        }
        for (target, id) in relay_failures {
            let _ = self.send_to(
                target,
                &Message::FetchFailed {
                    id,
                    message: reason.to_owned(),
                },
            );
        }
    }

    fn send_to(&self, conn_id: u64, message: &Message) -> Result<(), String> {
        match self.connections.get(&conn_id) {
            Some(connection) if connection.hello => connection.send(message),
            _ => Err("the other PC is not connected".into()),
        }
    }

    // -- local clipboard -------------------------------------------------------

    fn local_change(&mut self) {
        let Ok(read) = self.backend.read() else {
            return;
        };
        if self.suspend.active() {
            return;
        }
        if read.remote_origin {
            return;
        }
        self.drop_remote_files("the clipboard changed");
        self.local_files = None;
        self.cancel_all_send_jobs();
        if !read.sensitive {
            self.guard.observe(read.content, Instant::now());
        }
    }

    fn publish(&mut self, content: ClipboardContent) {
        if self.suspend.active() || !self.has_any_ready_peer() {
            return;
        }
        let result = if content.files.is_empty() {
            self.push_content_to(&content, None)
        } else {
            self.offer_files_to(&content)
        };
        match result {
            Ok(true) => {
                self.guard.note_sent(&content);
                set_status(&self.status, |status| {
                    status.last_sent = Some(format!("{} {}", content.kind(), timestamp()));
                    status.sent_count += 1;
                });
            }
            Ok(false) => {}
            Err(error) => self.set_error(error),
        }
    }

    /// Push text, HTML and image to all eligible peers except `exclude_conn`.
    fn push_content_to(
        &mut self,
        content: &ClipboardContent,
        exclude_conn: Option<u64>,
    ) -> Result<bool, String> {
        let targets = self.eligible_targets(exclude_conn);
        if targets.is_empty() {
            return Ok(false);
        }
        let candidates: [(BlobKind, Option<&[u8]>, u64, &str); 3] = [
            (
                BlobKind::Text,
                content.text.as_deref().map(str::as_bytes),
                MAX_TEXT_BYTES,
                "文字",
            ),
            (
                BlobKind::Html,
                content.html.as_deref().map(str::as_bytes),
                MAX_HTML_BYTES,
                "HTML",
            ),
            (
                BlobKind::Image,
                content.image.as_deref(),
                MAX_IMAGE_BYTES,
                "图片",
            ),
        ];
        let mut parts = Vec::new();
        let mut skipped = Vec::new();
        for (kind, bytes, limit, name) in candidates {
            match bytes {
                Some(bytes) if bytes.len() as u64 > limit => {
                    skipped.push(format!("{name}超过 {}", human_size(limit)));
                }
                Some(bytes) => parts.push((kind, bytes)),
                None => {}
            }
        }
        if !skipped.is_empty() && exclude_conn.is_none() {
            self.notifier
                .notify("Sean Toolbox", &format!("未同步：{}", skipped.join("，")));
        }
        if parts.is_empty() {
            return Ok(false);
        }
        if exclude_conn.is_none() {
            self.local_files = None;
            self.cancel_all_send_jobs();
        }
        let meta = |kind| {
            parts
                .iter()
                .find(|(part, _)| *part == kind)
                .map(|(_, bytes)| blob_meta(bytes))
        };
        let id = new_id();
        let offer = Message::Offer {
            id: id.clone(),
            text: meta(BlobKind::Text),
            html: meta(BlobKind::Html),
            image: meta(BlobKind::Image),
        };
        let offer_frame = offer.frame().map_err(|error| error.to_string())?;
        let owned_parts: Arc<Vec<(BlobKind, Vec<u8>)>> = Arc::new(
            parts
                .into_iter()
                .map(|(kind, bytes)| (kind, bytes.to_vec()))
                .collect(),
        );
        let seq = self.push_seq.fetch_add(1, Ordering::AcqRel) + 1;
        for conn_id in targets {
            let Some(connection) = self.connections.get(&conn_id) else {
                continue;
            };
            let outbound = connection.outbound.clone();
            outbound.wake_senders();
            let push_seq = self.push_seq.clone();
            let events = self.events.clone();
            let id = id.clone();
            let offer_frame = offer_frame.clone();
            let owned_parts = owned_parts.clone();
            thread::spawn(move || {
                let cancelled = || push_seq.load(Ordering::Acquire) != seq;
                let result = (|| -> Result<(), String> {
                    if !outbound.push_data(offer_frame, cancelled)? {
                        return Ok(());
                    }
                    for (kind, bytes) in owned_parts.iter() {
                        for (index, chunk) in bytes.chunks(CHUNK_BYTES).enumerate() {
                            let frame = Message::Chunk {
                                id: id.clone(),
                                kind: *kind,
                                offset: (index * CHUNK_BYTES) as u64,
                            }
                            .chunk_frame(chunk.to_vec())
                            .map_err(|error| error.to_string())?;
                            if !outbound.push_data(frame, cancelled)? {
                                return Ok(());
                            }
                        }
                        let end = Message::End {
                            id: id.clone(),
                            kind: *kind,
                        }
                        .frame()
                        .map_err(|error| error.to_string())?;
                        if !outbound.push_data(end, cancelled)? {
                            return Ok(());
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    let _ = events.send(Event::Closed(conn_id, error));
                }
            });
        }
        Ok(true)
    }

    /// Announce local files to all eligible peers.
    fn offer_files_to(&mut self, content: &ClipboardContent) -> Result<bool, String> {
        let targets = self.eligible_targets(None);
        if targets.is_empty() {
            return Ok(false);
        }
        let (manifest, roots) = match transfer::collect_manifest_with_roots(
            &content.files,
            self.settings.max_transfer_bytes,
        ) {
            Ok(collected) => collected,
            Err(transfer::TransferError::TooLarge(_)) => {
                self.notifier.notify(
                    "Sean Toolbox",
                    &format!(
                        "文件总大小超过 {}，不会同步",
                        human_size(self.settings.max_transfer_bytes)
                    ),
                );
                return Ok(false);
            }
            Err(error) => {
                self.fail(error.to_string());
                return Ok(false);
            }
        };
        let id = new_id();
        let offer_frame = Message::FileOffer {
            id: id.clone(),
            files: manifest.clone(),
        }
        .frame()
        .map_err(|error| error.to_string())?;
        if let Err(FrameError::TooLarge(_)) = offer_frame.encode() {
            self.notifier
                .notify("Sean Toolbox", "选中的文件数量过多，清单超出限制，不会同步");
            return Ok(false);
        }
        self.cancel_push();
        self.cancel_all_send_jobs();
        let mut sent_any = false;
        let mut failed = Vec::new();
        for conn_id in targets {
            if let Some(connection) = self.connections.get(&conn_id) {
                match connection.send_frame(offer_frame.clone()) {
                    Ok(()) => sent_any = true,
                    Err(error) => failed.push((conn_id, error)),
                }
            }
        }
        for (conn_id, error) in failed {
            self.disconnect(conn_id, error);
        }
        if !sent_any {
            return Err("the other PC is not connected".into());
        }
        self.local_files = Some(LocalFiles {
            id,
            manifest,
            roots,
        });
        Ok(true)
    }

    // -- peer messages ---------------------------------------------------------

    fn frame(&mut self, conn_id: u64, frame: Frame) -> Result<(), String> {
        let message = Message::from_frame(&frame).map_err(|error| error.to_string())?;
        if self.suspend.active() && !matches!(message, Message::Hello { .. } | Message::Ping) {
            if let Message::Fetch { id } = message {
                let _ = self.send_to(
                    conn_id,
                    &Message::FetchFailed {
                        id,
                        message: "peer clipboard sync is paused".into(),
                    },
                );
            }
            return Ok(());
        }
        if !matches!(message, Message::Hello { .. } | Message::Ping)
            && !self.is_peer_clipboard_allowed(conn_id)
        {
            if let Message::Fetch { id } = message {
                let _ = self.send_to(
                    conn_id,
                    &Message::FetchFailed {
                        id,
                        message: "clipboard sync is disabled for this device".into(),
                    },
                );
            }
            return Ok(());
        }
        match message {
            Message::Hello {
                proto_version,
                device_id,
                host_name,
            } => {
                if proto_version != PROTO_VERSION {
                    return Err(format!(
                        "the other PC runs protocol {proto_version}, this one {PROTO_VERSION}; update both"
                    ));
                }
                validate_device_id(&device_id)?;
                if let Some(connection) = self.connections.get_mut(&conn_id) {
                    connection.hello = true;
                    connection.device_id = Some(device_id);
                    connection.host_name = Some(host_name);
                }
                self.refresh_connection_status();
            }
            Message::Offer {
                id,
                text,
                html,
                image,
            } => {
                self.drop_remote_files("the other PC copied something new");
                let mut parts = HashMap::new();
                for (kind, meta, limit) in [
                    (BlobKind::Text, text, MAX_TEXT_BYTES),
                    (BlobKind::Html, html, MAX_HTML_BYTES),
                    (BlobKind::Image, image, MAX_IMAGE_BYTES),
                ] {
                    if let Some(meta) = meta {
                        if meta.size > limit {
                            return Err("the other PC announced an oversized item".into());
                        }
                        let capacity = meta.size.min(64 * 1024) as usize;
                        parts.insert(kind, (meta, Vec::with_capacity(capacity), false));
                    }
                }
                self.incoming.insert(conn_id, Incoming { id, parts });
            }
            Message::FileOffer { id, files } => self.file_offer(conn_id, id, files)?,
            Message::Fetch { id } => self.serve_fetch(conn_id, id)?,
            Message::FetchFailed { id, message } => self.file_failed(&id, message),
            Message::Chunk { id, kind, offset } => {
                self.chunk(conn_id, &id, kind, offset, &frame.data)?
            }
            Message::End { id, kind } => self.end(conn_id, &id, kind)?,
            Message::Cancel { id } => {
                self.cancel_send_job(conn_id, &id);
                let is_origin = self
                    .remote_files
                    .as_ref()
                    .is_some_and(|f| f.id == id && f.origin_conn == conn_id);
                if is_origin {
                    self.file_failed(&id, "the other PC cancelled the transfer".into());
                } else if let Some(files) = &mut self.remote_files
                    && files.id == id
                {
                    files.relay_live.remove(&conn_id);
                    files.relay_after_ready.remove(&conn_id);
                }
            }
            Message::Ping => {}
        }
        Ok(())
    }

    fn chunk(
        &mut self,
        conn_id: u64,
        id: &str,
        kind: BlobKind,
        offset: u64,
        data: &[u8],
    ) -> Result<(), String> {
        if kind == BlobKind::File {
            let relay_targets: Vec<u64>;
            let cancel_origin: bool;
            let fail_reason: Option<String>;
            {
                let Some(files) = &mut self.remote_files else {
                    return Ok(());
                };
                if files.id != id || files.origin_conn != conn_id {
                    return Ok(());
                }
                let FileState::Receiving {
                    sink,
                    done,
                    last_activity,
                    ..
                } = &mut files.state
                else {
                    return Ok(());
                };
                if let Err(error) = sink.write_chunk(&files.manifest, offset, data) {
                    cancel_origin = true;
                    fail_reason = Some(error.to_string());
                    relay_targets = Vec::new();
                } else {
                    *done += data.len() as u64;
                    *last_activity = Instant::now();
                    let (done, total) = (*done, files.manifest.total_size);
                    set_status(&self.status, |status| {
                        status.transfer = Some(Transfer {
                            receiving: true,
                            done,
                            total,
                        });
                    });
                    cancel_origin = false;
                    fail_reason = None;
                    relay_targets = files.relay_live.iter().copied().collect();
                }
            }
            if cancel_origin {
                let _ = self.send_to(conn_id, &Message::Cancel { id: id.to_owned() });
                if let Some(reason) = fail_reason {
                    self.file_failed(id, reason);
                }
                return Ok(());
            }
            if !relay_targets.is_empty()
                && let Ok(relay_frame) = (Message::Chunk {
                    id: id.to_owned(),
                    kind: BlobKind::File,
                    offset,
                })
                .chunk_frame(data.to_vec())
            {
                let mut dropped = Vec::new();
                for target in relay_targets {
                    if let Some(conn) = self.connections.get(&target) {
                        if conn.send_frame(relay_frame.clone()).is_err() {
                            dropped.push(target);
                        }
                    } else {
                        dropped.push(target);
                    }
                }
                if !dropped.is_empty()
                    && let Some(files) = &mut self.remote_files
                {
                    for target in dropped {
                        files.relay_live.remove(&target);
                    }
                }
            }
            return Ok(());
        }
        let Some(incoming) = self.incoming.get_mut(&conn_id) else {
            return Ok(());
        };
        if incoming.id != id {
            return Ok(());
        }
        let Some((meta, buffer, _)) = incoming.parts.get_mut(&kind) else {
            return Err("chunk for a part that was not announced".into());
        };
        if offset != buffer.len() as u64 || buffer.len() as u64 + data.len() as u64 > meta.size {
            return Err("out-of-order or oversized chunk".into());
        }
        buffer.extend_from_slice(data);
        Ok(())
    }

    fn end(&mut self, conn_id: u64, id: &str, kind: BlobKind) -> Result<(), String> {
        if kind == BlobKind::File {
            self.files_complete(conn_id, id);
            return Ok(());
        }
        let complete = {
            let Some(incoming) = self.incoming.get_mut(&conn_id) else {
                return Ok(());
            };
            if incoming.id != id {
                return Ok(());
            }
            let Some((meta, buffer, done)) = incoming.parts.get_mut(&kind) else {
                return Err("end for a part that was not announced".into());
            };
            if buffer.len() as u64 != meta.size || bytes_hash(buffer) != meta.hash {
                return Err("clipboard payload failed verification".into());
            }
            *done = true;
            incoming.parts.values().all(|(_, _, done)| *done)
        };
        if !complete {
            return Ok(());
        }
        let mut parts = self.incoming.remove(&conn_id).expect("checked above").parts;
        let mut take = |kind| parts.remove(&kind).map(|(_, bytes, _)| bytes);
        let content = ClipboardContent {
            text: take(BlobKind::Text).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            html: take(BlobKind::Html).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            image: take(BlobKind::Image),
            files: Vec::new(),
        };
        match self.backend.write(&content) {
            Ok(()) => {
                self.guard.note_received(&content);
                set_status(&self.status, |status| {
                    status.last_received = Some(format!("{} {}", content.kind(), timestamp()));
                    status.received_count += 1;
                });
            }
            Err(error) => self.fail(format!("写入剪贴板失败：{error}")),
        }
        // Star-hub fanout: relay to all other connected, clipboard-enabled clients.
        if self.settings.role == Role::Hub {
            let _ = self.push_content_to(&content, Some(conn_id));
        }
        Ok(())
    }

    // -- files: receiver & hub relay -------------------------------------------

    fn file_offer(&mut self, conn_id: u64, id: String, manifest: Manifest) -> Result<(), String> {
        validate_transfer_id(&id)?;
        manifest.validate()?;
        self.incoming.clear();
        self.drop_remote_files("the other PC copied something new");
        self.local_files = None;
        if manifest.total_size > self.settings.max_transfer_bytes {
            self.notifier.notify(
                "Sean Toolbox",
                &format!(
                    "对方复制的文件超过 {}，不会同步",
                    human_size(self.settings.max_transfer_bytes)
                ),
            );
            return Ok(());
        }
        if let Err(error) = self.backend.offer_files(&id, self.fetcher.clone()) {
            self.fail(format!("写入剪贴板失败：{error}"));
            return Ok(());
        }
        // Star-hub fanout: forward FileOffer to all other clipboard-enabled clients.
        if self.settings.role == Role::Hub
            && let Ok(offer_frame) = (Message::FileOffer {
                id: id.clone(),
                files: manifest.clone(),
            })
            .frame()
        {
            for target in self.eligible_targets(Some(conn_id)) {
                if let Some(conn) = self.connections.get(&target) {
                    let _ = conn.send_frame(offer_frame.clone());
                }
            }
        }
        self.remote_files = Some(RemoteFiles {
            id,
            origin_conn: conn_id,
            manifest,
            state: FileState::Idle,
            waiters: Vec::new(),
            relay_live: HashSet::new(),
            relay_after_ready: HashSet::new(),
        });
        Ok(())
    }

    fn begin_receive_from_origin(&mut self) -> Result<(u64, String), String> {
        let Some(files) = self.remote_files.as_mut() else {
            return Err("these files are no longer offered".into());
        };
        let origin_conn = files.origin_conn;
        if !self.connections.get(&origin_conn).is_some_and(|c| c.hello) {
            return Err("the source PC is not connected".into());
        }
        let sink = FileSink::create(&self.settings.cache_dir, &files.id, &files.manifest)
            .map_err(|error| error.to_string())?;
        let id = files.id.clone();
        let total = files.manifest.total_size;
        let now = Instant::now();
        files.state = FileState::Receiving {
            sink,
            done: 0,
            started: now,
            last_activity: now,
            announced: false,
        };
        set_status(&self.status, |status| {
            status.transfer = Some(Transfer {
                receiving: true,
                done: 0,
                total,
            });
        });
        Ok((origin_conn, id))
    }

    fn paste_request(&mut self, request: FetchRequest) {
        let Some(files) = self
            .remote_files
            .as_mut()
            .filter(|files| files.id == request.id)
        else {
            let _ = request.reply.send(Err(FetchError::Failed(
                "these files are no longer offered".into(),
            )));
            return;
        };
        if let FileState::Ready { paths, .. } = &files.state {
            if paths.iter().all(|path| path.exists()) {
                let _ = request.reply.send(Ok(paths.clone()));
                return;
            }
            files.state = FileState::Idle;
        }
        if matches!(files.state, FileState::Receiving { .. }) {
            files.waiters.push(request.reply);
            return;
        }
        let origin_connected = self
            .connections
            .get(&files.origin_conn)
            .is_some_and(|c| c.hello);
        if !origin_connected {
            let _ = request.reply.send(Err(FetchError::Failed(
                "the other PC is not connected".into(),
            )));
            self.notifier
                .notify("Sean Toolbox", "对方电脑未连接，无法获取文件");
            return;
        }
        match self.begin_receive_from_origin() {
            Ok((origin_conn, id)) => {
                if let Some(files) = self.remote_files.as_mut() {
                    files.waiters.push(request.reply);
                }
                if let Err(error) = self.send_to(origin_conn, &Message::Fetch { id: id.clone() }) {
                    self.file_failed(&id, error);
                }
            }
            Err(error) => {
                let _ = request.reply.send(Err(FetchError::Failed(error.clone())));
                self.fail(format!("无法创建接收目录：{error}"));
            }
        }
    }

    fn files_complete(&mut self, conn_id: u64, id: &str) {
        let Some(files) = self.remote_files.as_mut().filter(|files| {
            files.id == id
                && files.origin_conn == conn_id
                && matches!(files.state, FileState::Receiving { .. })
        }) else {
            return;
        };
        let FileState::Receiving {
            sink, announced, ..
        } = std::mem::replace(&mut files.state, FileState::Idle)
        else {
            return;
        };
        let relay_live: Vec<u64> = files.relay_live.drain().collect();
        let relay_after_ready: Vec<u64> = files.relay_after_ready.drain().collect();
        let manifest = files.manifest.clone();
        set_status(&self.status, |status| status.transfer = None);
        match sink.finish(&manifest) {
            Ok(paths) => {
                let dir = paths
                    .first()
                    .and_then(|path| path.parent())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.settings.cache_dir.clone());
                for waiter in files.waiters.drain(..) {
                    let _ = waiter.send(Ok(paths.clone()));
                }
                let ready_paths = paths.clone();
                files.state = FileState::Ready { dir, paths };
                if announced {
                    self.notifier
                        .notify("Sean Toolbox", "文件已就绪，可以粘贴了");
                }
                set_status(&self.status, |status| {
                    status.last_received = Some(format!("Files {}", timestamp()));
                    status.received_count += 1;
                });
                // Notify live-relayed peers that the file stream is complete.
                for target in relay_live {
                    let _ = self.send_to(
                        target,
                        &Message::End {
                            id: id.to_owned(),
                            kind: BlobKind::File,
                        },
                    );
                }
                // Serve clients that joined after streaming started from the now-ready cache.
                for target in relay_after_ready {
                    let _ = self.spawn_cached_sender(target, id, &manifest, &ready_paths);
                }
                self.cleanup();
            }
            Err(error) => {
                for waiter in files.waiters.drain(..) {
                    let _ = waiter.send(Err(FetchError::Failed(error.to_string())));
                }
                for target in relay_live.into_iter().chain(relay_after_ready) {
                    let _ = self.send_to(
                        target,
                        &Message::FetchFailed {
                            id: id.to_owned(),
                            message: error.to_string(),
                        },
                    );
                }
                self.fail(format!("接收文件失败：{error}"));
            }
        }
    }

    fn file_failed(&mut self, id: &str, message: String) {
        let Some(files) = self.remote_files.as_mut().filter(|files| files.id == id) else {
            return;
        };
        let state = std::mem::replace(&mut files.state, FileState::Idle);
        let was_receiving = matches!(state, FileState::Receiving { .. });
        let had_local_waiters = !files.waiters.is_empty();
        if let FileState::Receiving { sink, .. } = state {
            sink.cancel();
        }
        if was_receiving {
            set_status(&self.status, |status| status.transfer = None);
        }
        for waiter in files.waiters.drain(..) {
            let _ = waiter.send(Err(FetchError::Failed(message.clone())));
        }
        let relay_targets: Vec<u64> = files
            .relay_live
            .drain()
            .chain(files.relay_after_ready.drain())
            .collect();
        if was_receiving && had_local_waiters {
            self.fail(format!("获取文件失败：{message}"));
        }
        for target in relay_targets {
            let _ = self.send_to(
                target,
                &Message::FetchFailed {
                    id: id.to_owned(),
                    message: message.clone(),
                },
            );
        }
    }

    fn drop_remote_files(&mut self, reason: &str) {
        let Some(mut files) = self.remote_files.take() else {
            return;
        };
        if let FileState::Receiving { sink, .. } =
            std::mem::replace(&mut files.state, FileState::Idle)
        {
            sink.cancel();
            let _ = self.send_to(
                files.origin_conn,
                &Message::Cancel {
                    id: files.id.clone(),
                },
            );
            set_status(&self.status, |status| status.transfer = None);
        }
        for waiter in files.waiters.drain(..) {
            let _ = waiter.send(Err(FetchError::Failed(reason.to_owned())));
        }
        for target in files
            .relay_live
            .drain()
            .chain(files.relay_after_ready.drain())
        {
            let _ = self.send_to(
                target,
                &Message::FetchFailed {
                    id: files.id.clone(),
                    message: reason.to_owned(),
                },
            );
        }
    }

    // -- files: sender ---------------------------------------------------------

    fn spawn_file_sender(
        &mut self,
        target_conn: u64,
        id: String,
        manifest: Manifest,
        roots: HashMap<String, PathBuf>,
    ) -> Result<(), String> {
        let key = (target_conn, id.clone());
        if self.send_jobs.contains_key(&key) {
            return Ok(());
        }
        let connection = self.connections.get(&target_conn).ok_or("not connected")?;
        let cancel = Arc::new(AtomicBool::new(false));
        let sender = FileSender {
            id: id.clone(),
            manifest,
            roots,
            outbound: connection.outbound.clone(),
            cancel: cancel.clone(),
            status: self.status.clone(),
        };
        let events = self.events.clone();
        thread::spawn(move || {
            let id = sender.id.clone();
            let result = sender.run();
            let _ = events.send(Event::SendDone(target_conn, id, result));
        });
        self.send_jobs.insert(key, SendJob { cancel });
        Ok(())
    }

    fn spawn_cached_sender(
        &mut self,
        target_conn: u64,
        id: &str,
        manifest: &Manifest,
        paths: &[PathBuf],
    ) -> Result<(), String> {
        let mut roots = HashMap::new();
        for path in paths {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                roots.insert(name.to_owned(), path.clone());
            }
        }
        self.spawn_file_sender(target_conn, id.to_owned(), manifest.clone(), roots)
    }

    fn serve_fetch(&mut self, requester_conn: u64, id: String) -> Result<(), String> {
        if let Some(local) = self.local_files.as_ref().filter(|local| local.id == id) {
            let manifest = local.manifest.clone();
            let roots = local.roots.clone();
            return self.spawn_file_sender(requester_conn, id, manifest, roots);
        }
        // Star-hub on-demand file relay: another client requests files offered by `origin_conn`.
        if self.settings.role == Role::Hub
            && self
                .remote_files
                .as_ref()
                .is_some_and(|f| f.id == id && f.origin_conn != requester_conn)
        {
            enum RelayAction {
                ServeCached(Manifest, Vec<PathBuf>),
                StartOriginFetch,
                JoinLive,
                JoinAfterReady,
            }
            let action = {
                let files = self.remote_files.as_mut().unwrap();
                match &files.state {
                    FileState::Ready { paths, .. } if paths.iter().all(|p| p.exists()) => {
                        RelayAction::ServeCached(files.manifest.clone(), paths.clone())
                    }
                    FileState::Ready { .. } => {
                        files.state = FileState::Idle;
                        RelayAction::StartOriginFetch
                    }
                    FileState::Idle => RelayAction::StartOriginFetch,
                    FileState::Receiving { done, .. } => {
                        if *done == 0 {
                            RelayAction::JoinLive
                        } else {
                            RelayAction::JoinAfterReady
                        }
                    }
                }
            };
            match action {
                RelayAction::ServeCached(manifest, paths) => {
                    return self.spawn_cached_sender(requester_conn, &id, &manifest, &paths);
                }
                RelayAction::JoinLive => {
                    if let Some(files) = self.remote_files.as_mut() {
                        files.relay_live.insert(requester_conn);
                    }
                    return Ok(());
                }
                RelayAction::JoinAfterReady => {
                    if let Some(files) = self.remote_files.as_mut() {
                        files.relay_after_ready.insert(requester_conn);
                    }
                    return Ok(());
                }
                RelayAction::StartOriginFetch => {
                    match self.begin_receive_from_origin() {
                        Ok((origin_conn, id)) => {
                            if let Some(files) = self.remote_files.as_mut() {
                                files.relay_live.insert(requester_conn);
                            }
                            if let Err(error) =
                                self.send_to(origin_conn, &Message::Fetch { id: id.clone() })
                            {
                                self.file_failed(&id, error);
                            }
                        }
                        Err(error) => {
                            let _ = self.send_to(
                                requester_conn,
                                &Message::FetchFailed { id, message: error },
                            );
                        }
                    }
                    return Ok(());
                }
            }
        }
        self.send_to(
            requester_conn,
            &Message::FetchFailed {
                id,
                message: "a newer copy replaced these files".into(),
            },
        )
    }

    fn send_done(&mut self, conn_id: u64, id: String, outcome: SendOutcome) {
        if self.send_jobs.remove(&(conn_id, id.clone())).is_none() {
            return;
        }
        if self.send_jobs.is_empty() {
            set_status(&self.status, |status| {
                if status.transfer.is_some_and(|transfer| !transfer.receiving) {
                    status.transfer = None;
                }
            });
        }
        match outcome {
            SendOutcome::Completed => set_status(&self.status, |status| {
                status.last_sent = Some(format!("Files {}", timestamp()));
            }),
            SendOutcome::Cancelled => {}
            SendOutcome::Failed(error) => {
                let _ = self.send_to(
                    conn_id,
                    &Message::FetchFailed {
                        id,
                        message: error.clone(),
                    },
                );
                self.set_error(error);
            }
        }
    }

    fn cancel_send_job(&mut self, conn_id: u64, id: &str) {
        if let Some(job) = self.send_jobs.remove(&(conn_id, id.to_owned())) {
            job.cancel.store(true, Ordering::Release);
            if let Some(connection) = self.connections.get(&conn_id) {
                connection.outbound.wake_senders();
            }
            if self.send_jobs.is_empty() {
                set_status(&self.status, |status| {
                    if status.transfer.is_some_and(|transfer| !transfer.receiving) {
                        status.transfer = None;
                    }
                });
            }
        }
    }

    fn cancel_send_jobs_for(&mut self, conn_id: u64) {
        let keys: Vec<(u64, String)> = self
            .send_jobs
            .keys()
            .filter(|(c, _)| *c == conn_id)
            .cloned()
            .collect();
        for (_, id) in keys {
            self.cancel_send_job(conn_id, &id);
        }
    }

    fn cancel_all_send_jobs(&mut self) {
        for ((conn_id, _), job) in self.send_jobs.drain() {
            job.cancel.store(true, Ordering::Release);
            if let Some(connection) = self.connections.get(&conn_id) {
                connection.outbound.wake_senders();
            }
        }
        set_status(&self.status, |status| {
            if status.transfer.is_some_and(|transfer| !transfer.receiving) {
                status.transfer = None;
            }
        });
    }
}

/// Streams announced files to one peer on its own thread.
struct FileSender {
    id: String,
    manifest: Manifest,
    roots: HashMap<String, PathBuf>,
    outbound: Arc<OutboundQueue>,
    cancel: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
}

impl FileSender {
    fn run(self) -> SendOutcome {
        let total = self.manifest.total_size;
        let mut offset = 0u64;
        let mut buffer = vec![0u8; CHUNK_BYTES];
        let cancelled = || self.cancel.load(Ordering::Acquire);
        for entry in &self.manifest.entries {
            if cancelled() {
                return SendOutcome::Cancelled;
            }
            let (path, mut file) = match self.open_local_file(&entry.path) {
                Ok(opened) => opened,
                Err(error) => return SendOutcome::Failed(error),
            };
            let size = match file.metadata() {
                Ok(meta) => meta.len(),
                Err(error) => return SendOutcome::Failed(error.to_string()),
            };
            if size != entry.size {
                return SendOutcome::Failed(format!(
                    "{} changed after it was copied",
                    path.display()
                ));
            }
            let mut sent = 0u64;
            while sent < entry.size {
                if cancelled() {
                    return SendOutcome::Cancelled;
                }
                let want = (entry.size - sent).min(CHUNK_BYTES as u64) as usize;
                let count = match file.read(&mut buffer[..want]) {
                    Ok(count) => count,
                    Err(error) => {
                        return SendOutcome::Failed(format!("read {}: {error}", path.display()));
                    }
                };
                if count == 0 {
                    return SendOutcome::Failed(format!(
                        "{} changed after it was copied",
                        path.display()
                    ));
                }
                let frame = match (Message::Chunk {
                    id: self.id.clone(),
                    kind: BlobKind::File,
                    offset: offset + sent,
                })
                .chunk_frame(buffer[..count].to_vec())
                {
                    Ok(frame) => frame,
                    Err(error) => return SendOutcome::Failed(error.to_string()),
                };
                match self.outbound.push_data(frame, cancelled) {
                    Ok(true) => {}
                    Ok(false) | Err(_) => return SendOutcome::Cancelled,
                }
                sent += count as u64;
                let done = offset + sent;
                set_status(&self.status, |status| {
                    if !cancelled() && !status.transfer.is_some_and(|transfer| transfer.receiving) {
                        status.transfer = Some(Transfer {
                            receiving: false,
                            done,
                            total,
                        });
                    }
                });
            }
            offset += entry.size;
        }
        let end = match (Message::End {
            id: self.id.clone(),
            kind: BlobKind::File,
        })
        .frame()
        {
            Ok(frame) => frame,
            Err(error) => return SendOutcome::Failed(error.to_string()),
        };
        match self.outbound.push_data(end, cancelled) {
            Ok(true) => SendOutcome::Completed,
            Ok(false) | Err(_) => SendOutcome::Cancelled,
        }
    }

    fn open_local_file(&self, wire: &str) -> Result<(PathBuf, std::fs::File), String> {
        let mut parts = wire.split('/');
        let root = parts.next().unwrap_or_default();
        let base = self
            .roots
            .get(root)
            .ok_or_else(|| format!("{root} is no longer available"))?;
        let rest: Vec<&str> = parts.collect();
        transfer::open_regular_file_nofollow(base, &rest)
    }
}

fn set_status(status: &Arc<Mutex<Status>>, update: impl FnOnce(&mut Status)) {
    if let Ok(mut status) = status.lock() {
        update(&mut status);
    }
}

fn new_id() -> String {
    let mut bytes = [0u8; 8];
    rand::fill(&mut bytes);
    crate::model::hex(&bytes)
}

fn timestamp() -> String {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs().to_string())
        .unwrap_or_default()
}

fn human_size(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= 1024 * MIB {
        format!("{:.1} GB", bytes as f64 / (1024 * MIB) as f64)
    } else if bytes >= MIB {
        format!("{:.0} MB", bytes as f64 / MIB as f64)
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).ceil())
    }
}

#[cfg(test)]
mod tests;
