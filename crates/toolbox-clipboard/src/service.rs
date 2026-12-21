//! Clipboard bridge service.
//!
//! One worker thread owns all state and blocks on a single event channel:
//! local clipboard changes, frames from the peer, paste requests from the
//! backend and a one-second timer. Each connection has a reader thread
//! (blocking reads) and a writer thread (draining a bounded queue), so nothing
//! polls the network.
//!
//! Text, HTML and images are pushed right after a local copy. Files are only
//! announced (`FileOffer`); the receiver asks for them (`Fetch`) when an
//! application pastes. A paste waits up to [`PASTE_WAIT`]; a longer transfer
//! keeps running, a notification says when it is ready, and the next paste is
//! served from the receive cache.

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
    collections::{HashMap, VecDeque},
    io::{ErrorKind, Read, Write},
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
const MAX_PENDING_HANDSHAKES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Listen,
    Connect,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Listen => "listen",
            Self::Connect => "connect",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub role: Role,
    pub listen: String,
    pub peer: String,
    pub max_transfer_bytes: u64,
    pub key_path: PathBuf,
    pub cache_dir: PathBuf,
    pub host_name: String,
    /// Pause the bridge while another clipboard synchronizer is controlling
    /// this desktop. The library default is off; the application enables it.
    pub suspend: SuspendSettings,
    /// Close the connection when nothing arrives for this long. Both sides
    /// send a ping every [`HEARTBEAT`], so a live peer is never silent.
    pub silence_timeout: Duration,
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
        Self {
            role,
            listen: listen.into(),
            peer: peer.into(),
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
            key_path,
            cache_dir,
            host_name: host_name.into(),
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
/// clipboard payloads (such as sensitive or local-only memos) to the peer.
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
    active_stream: Arc<Mutex<Option<TcpStream>>>,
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

    /// Pause or resume synchronizing with the peer. Pausing discards the
    /// current debounce state so a resume never replays what was copied while
    /// another clipboard synchronizer owned the selection.
    ///
    /// Waits briefly for the service to apply the change so an IPC response
    /// can carry the updated status instead of the previous one.
    pub fn set_manual_suspend(&self, paused: bool) {
        let (ack, applied) = mpsc::channel();
        if self.events.send(Event::ManualSuspend(paused, ack)).is_ok() {
            let _ = applied.recv_timeout(Duration::from_millis(250));
        }
    }

    /// Suppress forwarding the specified local clipboard content to the remote
    /// peer for a short window (used for sensitive or local-only memos).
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
        if let Some(stream) = self.active_stream.lock().unwrap().take() {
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
    let key =
        crypto::read_key(&settings.key_path).map_err(|error| format!("clipboard key: {error}"))?;
    // Bind the listening socket BEFORE spawning background watchers so a bind
    // error returns cleanly without leaking `backend` or `remote_session` threads.
    let listener = match settings.role {
        Role::Listen => Some(
            TcpListener::bind(&settings.listen)
                .map_err(|error| format!("cannot listen on {}: {error}", settings.listen))?,
        ),
        Role::Connect => None,
    };
    // Start paused when a session is already active: otherwise the backend's
    // initial selection event could be sent before the watcher reports it.
    let initial_remote = crate::remote_session::detect_now(&settings.suspend);
    let status = Arc::new(Mutex::new(Status {
        enabled: true,
        role: settings.role.as_str().into(),
        peer: match settings.role {
            Role::Connect => settings.peer.clone(),
            Role::Listen => settings.listen.clone(),
        },
        suspended: initial_remote.is_some(),
        suspended_by: initial_remote.clone(),
        ..Default::default()
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let need_link = Arc::new((Mutex::new(true), Condvar::new()));
    let active_stream = Arc::new(Mutex::new(None));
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
            let (peer, need_link) = (settings.peer.clone(), need_link.clone());
            thread::spawn(move || {
                connect_loop(peer, key, events, stop, stop_signal, status, need_link);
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
        active_stream: active_stream.clone(),
        guard: LoopGuard::new(),
        connection: None,
        next_connection: 0,
        push_seq: Arc::new(AtomicU64::new(0)),
        incoming: None,
        remote_files: None,
        local_files: None,
        send_job: None,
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
        active_stream,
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
        peer_hello: bool,
    },
    Frame(u64, Frame),
    Closed(u64, String),
    SendDone(String, SendOutcome),
    RemoteSession(Option<String>),
    ManualSuspend(bool, Sender<()>),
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
    handshake_with_deadline(stream, initiator, key, Instant::now() + HANDSHAKE_TIMEOUT)
}

fn handshake_with_deadline(
    mut stream: TcpStream,
    initiator: bool,
    key: &[u8; crypto::KEY_BYTES],
    deadline: Instant,
) -> Result<(TcpStream, Session), String> {
    // Frames are small and a paste waits for them: disable Nagle.
    stream
        .set_nodelay(true)
        .map_err(|error| error.to_string())?;
    let session = if initiator {
        Session::initiator_with_deadline(&mut stream, key, deadline)
    } else {
        Session::responder_with_deadline(&mut stream, key, deadline)
    }
    .map_err(|error| format!("Noise handshake: {error}"))?;
    Ok((stream, session))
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
/// transport-encrypted `Message::Hello` before replacing any live peer.
///
/// In `Noise_NNpsk0`, Message 1 depends only on `(psk, e_i)`, so a passive
/// observer could replay Message 1 and make `Session::responder` succeed.
/// Requiring a valid `ee`-encrypted `Hello` proves the peer possesses `e_i`'s
/// private key and prevents unauthenticated replay eviction.
fn responder_handshake(
    stream: TcpStream,
    key: &[u8; crypto::KEY_BYTES],
) -> Result<(TcpStream, Session), String> {
    responder_handshake_with_deadline(stream, key, Instant::now() + HANDSHAKE_TIMEOUT)
}

fn responder_handshake_with_deadline(
    stream: TcpStream,
    key: &[u8; crypto::KEY_BYTES],
    deadline: Instant,
) -> Result<(TcpStream, Session), String> {
    let (mut stream, session) = handshake_with_deadline(stream, false, key, deadline)?;
    let session = Mutex::new(session);
    let frame = read_frame_deadline(&mut stream, &session, deadline)?;
    let message = Message::from_frame(&frame).map_err(|error| error.to_string())?;
    match message {
        Message::Hello { proto_version, .. } => {
            if proto_version != PROTO_VERSION {
                return Err(format!(
                    "the other PC runs protocol {proto_version}, this one {PROTO_VERSION}; update both"
                ));
            }
        }
        _ => return Err("peer did not start with Hello".into()),
    }
    Ok((stream, session.into_inner().unwrap()))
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
                        Ok((stream, session)) => {
                            if !stop.load(Ordering::Acquire) {
                                let _ = events.send(Event::Connected {
                                    stream,
                                    session,
                                    peer_hello: true,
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

fn connect_loop(
    peer: String,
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
        match dial(&peer, &key) {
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
                        peer_hello: false,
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
    // Resolve on every attempt so a host name follows address changes.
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

/// Bounded outbound frame queue shared between the worker (non-blocking
/// control frames) and background streaming threads (`PushJob` / `FileSender`).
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

    /// Enqueue a small control frame without blocking the worker thread.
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

    /// Enqueue a streaming data frame, waiting for backpressure space unless
    /// the queue closes or `cancelled()` becomes true. Checking `cancelled()`
    /// under the lock ensures stale background senders can never enqueue a
    /// frame after a newer copy supersedes them.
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
        // Acquire `self.state` before notifying `space` so a sender in
        // `push_data` cannot observe `!cancelled()` and sleep after the notify.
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
    last_ping: Instant,
}

impl Connection {
    fn open(
        id: u64,
        stream: TcpStream,
        session: Session,
        silence: Duration,
        events: Sender<Event>,
        peer_hello: bool,
    ) -> Result<Self, String> {
        // The read timeout doubles as the dead-peer detector.
        stream
            .set_read_timeout(Some(silence))
            .map_err(|error| error.to_string())?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|error| error.to_string())?;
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

        Ok(Self {
            id,
            stream,
            outbound,
            hello: peer_hello,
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
    let cipher = session
        .lock()
        .unwrap()
        .seal(&plain)
        .map_err(|error| error.to_string())?;
    let len = u16::try_from(cipher.len()).map_err(|_| "ciphertext too large")?;
    // One write per frame: a separate length write would be its own segment.
    let mut packet = Vec::with_capacity(2 + cipher.len());
    packet.extend_from_slice(&len.to_be_bytes());
    packet.extend_from_slice(&cipher);
    stream
        .write_all(&packet)
        .map_err(|error| format!("write: {error}"))
}

fn read_frame_deadline(
    stream: &mut TcpStream,
    session: &Mutex<Session>,
    deadline: Instant,
) -> Result<Frame, String> {
    fn map_err(error: std::io::Error) -> String {
        match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "handshake timed out".to_string(),
            ErrorKind::UnexpectedEof => "peer closed the connection".to_string(),
            _ => format!("read: {error}"),
        }
    }
    let mut length = [0u8; 2];
    crypto::read_exact_deadline(stream, &mut length, deadline).map_err(map_err)?;
    let length = u16::from_be_bytes(length) as usize;
    if length < 16 {
        return Err("invalid transport frame length".into());
    }
    let mut cipher = vec![0u8; length];
    crypto::read_exact_deadline(stream, &mut cipher, deadline).map_err(map_err)?;
    let plain = session
        .lock()
        .unwrap()
        .open(&cipher)
        .map_err(|error| error.to_string())?;
    Frame::decode(&plain).map_err(|error| error.to_string())
}

fn read_frame(stream: &mut TcpStream, session: &Mutex<Session>) -> Result<Frame, String> {
    fn read(stream: &mut TcpStream, buffer: &mut [u8]) -> Result<(), String> {
        stream
            .read_exact(buffer)
            .map_err(|error| match error.kind() {
                ErrorKind::WouldBlock | ErrorKind::TimedOut => "peer silent".to_string(),
                ErrorKind::UnexpectedEof => "peer closed the connection".to_string(),
                _ => format!("read: {error}"),
            })
    }
    let mut length = [0u8; 2];
    read(stream, &mut length)?;
    let length = u16::from_be_bytes(length) as usize;
    if length < 16 {
        return Err("invalid transport frame length".into());
    }
    let mut cipher = vec![0u8; length];
    read(stream, &mut cipher)?;
    let plain = session
        .lock()
        .unwrap()
        .open(&cipher)
        .map_err(|error| error.to_string())?;
    Frame::decode(&plain).map_err(|error| error.to_string())
}

// ---------------------------------------------------------------------------
// Worker state

/// Text/HTML/image payloads being received for one `Offer`.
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

/// Files the peer announced and that are on the local clipboard.
struct RemoteFiles {
    id: String,
    manifest: Manifest,
    state: FileState,
    waiters: Vec<Sender<FetchResult>>,
}

/// Files copied locally and announced to the peer.
struct LocalFiles {
    id: String,
    manifest: Manifest,
    roots: HashMap<String, PathBuf>,
}

struct SendJob {
    id: String,
    cancel: Arc<AtomicBool>,
}

/// Automatic and manual suspension. `remote` keeps the detected process name
/// while `resume_at` runs down, so the status stays readable during recovery.
#[derive(Default)]
struct SuspendState {
    manual: bool,
    /// The session the watcher currently reports.
    remote: Option<String>,
    /// The last session name, kept during the recovery delay for display.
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
    active_stream: Arc<Mutex<Option<TcpStream>>>,
    guard: LoopGuard,
    connection: Option<Connection>,
    next_connection: u64,
    push_seq: Arc<AtomicU64>,
    incoming: Option<Incoming>,
    remote_files: Option<RemoteFiles>,
    local_files: Option<LocalFiles>,
    send_job: Option<SendJob>,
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
        if let Some(connection) = self.connection.take() {
            connection.close();
        }
        *self.active_stream.lock().unwrap() = None;
        self.cancel_push();
        self.cancel_send_job();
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
            Event::Frame(id, frame) => {
                if self.is_current(id)
                    && let Err(error) = self.frame(frame)
                {
                    self.disconnect(error);
                }
            }
            Event::Closed(id, error) => {
                if self.is_current(id) {
                    self.disconnect(error);
                }
            }
            Event::SendDone(id, result) => self.send_done(id, result),
            Event::RemoteSession(session) => self.remote_session_changed(session),
            Event::ManualSuspend(paused, ack) => {
                self.set_manual_suspend(paused);
                let _ = ack.send(());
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

    fn is_current(&self, id: u64) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|connection| connection.id == id)
    }

    fn connected_peer(&self) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|connection| connection.hello)
    }

    fn timers(&mut self) {
        let now = Instant::now();
        if let Some(connection) = &mut self.connection
            && connection.hello
            && now.duration_since(connection.last_ping) >= HEARTBEAT
        {
            connection.last_ping = now;
            let _ = connection.send(&Message::Ping);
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
                timed_out_receive = Some(files.id.clone());
            } else if !*announced && now.duration_since(*started) >= PASTE_WAIT {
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
        if let Some(id) = timed_out_receive {
            let _ = self.send(&Message::Cancel { id: id.clone() });
            self.file_failed(&id, "file transfer timed out".into());
        }
        if now.duration_since(self.last_cleanup) >= CLEANUP_INTERVAL {
            self.cleanup();
        }
    }

    /// A remote-control process appeared or went away. A disappeared session
    /// keeps the bridge paused for `recover_delay`, so a process restart or a
    /// codec switch does not briefly resume it in the middle of a session.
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

    /// Stop touching the local clipboard in either direction. Pending sends,
    /// incoming payloads and announced files from the other side are dropped,
    /// so a later resume cannot replay what another synchronizer owned.
    fn begin_suspend(&mut self) {
        self.guard.reset();
        self.incoming = None;
        self.cancel_push();
        self.cancel_send_job();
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
        self.incoming = None;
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
        // An expired or evicted current item is fetched again on paste.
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
        let (lock, cvar) = &*self.need_link;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }

    fn cancel_push(&self) {
        self.push_seq.fetch_add(1, Ordering::AcqRel);
        if let Some(connection) = &self.connection {
            connection.outbound.wake_senders();
        }
    }

    fn connected(&mut self, stream: TcpStream, session: Session, peer_hello: bool) {
        if let Some(old) = self.connection.take() {
            old.close();
            self.connection_lost("replaced by a new connection");
        }
        self.next_connection += 1;
        let id = self.next_connection;
        let peer = stream.peer_addr().map(|address| address.to_string()).ok();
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
            host_name: self.settings.host_name.clone(),
        };
        match opened.and_then(|connection| connection.send(&hello).map(|()| connection)) {
            Ok(connection) => {
                *self.active_stream.lock().unwrap() = cloned_stream;
                self.connection = Some(connection);
                set_status(&self.status, |status| {
                    if let Some(peer) = peer {
                        status.peer = peer;
                    }
                    if peer_hello {
                        status.connected = true;
                        status.last_error = None;
                    }
                });
            }
            Err(error) => {
                self.set_error(error);
                self.request_link();
            }
        }
    }

    fn disconnect(&mut self, error: String) {
        if let Some(connection) = self.connection.take() {
            connection.close();
        }
        *self.active_stream.lock().unwrap() = None;
        self.request_link();
        set_status(&self.status, |status| {
            status.connected = false;
            status.last_error = Some(error);
        });
        self.connection_lost("connection lost");
    }

    /// Abort transfers that belonged to the closed connection.
    fn connection_lost(&mut self, reason: &str) {
        self.incoming = None;
        self.cancel_push();
        self.cancel_send_job();
        if let Some(files) = &mut self.remote_files
            && matches!(files.state, FileState::Receiving { .. })
        {
            if let FileState::Receiving { sink, .. } =
                std::mem::replace(&mut files.state, FileState::Idle)
            {
                sink.cancel();
            }
            for waiter in files.waiters.drain(..) {
                let _ = waiter.send(Err(FetchError::Failed(reason.to_owned())));
            }
            set_status(&self.status, |status| status.transfer = None);
        }
    }

    fn send(&self, message: &Message) -> Result<(), String> {
        match &self.connection {
            Some(connection) if connection.hello => connection.send(message),
            _ => Err("the other PC is not connected".into()),
        }
    }

    // -- local clipboard -------------------------------------------------------

    fn local_change(&mut self) {
        // Always drain the backend's in-memory `latest` slot (even while
        // suspended) so paused copies are discarded and do not pin memory.
        let Ok(read) = self.backend.read() else {
            return;
        };
        if self.suspend.active() {
            return;
        }
        if read.remote_origin {
            return;
        }
        // Any non-remote local clipboard change replaces announced files on
        // both sides (including sensitive or oversized copies that won't send
        // an Offer).
        self.drop_remote_files("the clipboard changed");
        self.local_files = None;
        self.cancel_send_job();
        if !read.sensitive {
            self.guard.observe(read.content, Instant::now());
        }
    }

    /// Send a debounced local copy to the peer.
    fn publish(&mut self, content: ClipboardContent) {
        if self.suspend.active() || !self.connected_peer() {
            return;
        }
        let result = if content.files.is_empty() {
            self.push_content(&content)
        } else {
            self.offer_files(&content)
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
            Err(error) => self.disconnect(error),
        }
    }

    /// Push text, HTML and image. Oversized parts are skipped with a
    /// notification. Returns whether anything was sent.
    fn push_content(&mut self, content: &ClipboardContent) -> Result<bool, String> {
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
        if !skipped.is_empty() {
            self.notifier
                .notify("Sean Toolbox", &format!("未同步：{}", skipped.join("，")));
        }
        if parts.is_empty() {
            return Ok(false);
        }
        self.local_files = None;
        self.cancel_send_job();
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
        let owned_parts: Vec<(BlobKind, Vec<u8>)> = parts
            .into_iter()
            .map(|(kind, bytes)| (kind, bytes.to_vec()))
            .collect();
        let connection = self.connection.as_ref().ok_or("not connected")?;
        let seq = self.push_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let outbound = connection.outbound.clone();
        outbound.wake_senders();
        let conn_id = connection.id;
        let push_seq = self.push_seq.clone();
        let events = self.events.clone();
        // Stream blob chunks on a background thread so a large image or slow
        // TCP link never blocks Worker heartbeats, pastes, or shutdown.
        thread::spawn(move || {
            let cancelled = || push_seq.load(Ordering::Acquire) != seq;
            let result = (|| -> Result<(), String> {
                if !outbound.push_data(offer_frame, cancelled)? {
                    return Ok(());
                }
                for (kind, bytes) in &owned_parts {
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
        Ok(true)
    }

    /// Announce local files. Returns whether the offer was sent.
    fn offer_files(&mut self, content: &ClipboardContent) -> Result<bool, String> {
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
        // Verify the manifest fits in a single Noise frame BEFORE sending so a
        // large file list notifies gracefully instead of tearing down the link.
        if let Err(FrameError::TooLarge(_)) = offer_frame.encode() {
            self.notifier
                .notify("Sean Toolbox", "选中的文件数量过多，清单超出限制，不会同步");
            return Ok(false);
        }
        self.cancel_push();
        self.cancel_send_job();
        match &self.connection {
            Some(connection) if connection.hello => connection.send_frame(offer_frame)?,
            _ => return Err("the other PC is not connected".into()),
        }
        self.local_files = Some(LocalFiles {
            id,
            manifest,
            roots,
        });
        Ok(true)
    }

    // -- peer messages ---------------------------------------------------------

    fn frame(&mut self, frame: Frame) -> Result<(), String> {
        let message = Message::from_frame(&frame).map_err(|error| error.to_string())?;
        // Keep the connection alive while paused, but discard clipboard and
        // file traffic: writing it would overwrite the other synchronizer.
        if self.suspend.active() && !matches!(message, Message::Hello { .. } | Message::Ping) {
            // Tell the peer immediately when it requests files while we are
            // paused so its receiver does not stay stuck in Receiving forever.
            if let Message::Fetch { id } = message {
                let _ = self.send(&Message::FetchFailed {
                    id,
                    message: "peer clipboard sync is paused".into(),
                });
            }
            return Ok(());
        }
        match message {
            Message::Hello { proto_version, .. } => {
                if proto_version != PROTO_VERSION {
                    return Err(format!(
                        "the other PC runs protocol {proto_version}, this one {PROTO_VERSION}; update both"
                    ));
                }
                if let Some(connection) = &mut self.connection {
                    connection.hello = true;
                }
                set_status(&self.status, |status| {
                    status.connected = true;
                    status.last_error = None;
                });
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
                        // Cap upfront allocation to avoid allocating up to 96 MiB
                        // from a single tiny control frame before data arrives.
                        let capacity = meta.size.min(64 * 1024) as usize;
                        parts.insert(kind, (meta, Vec::with_capacity(capacity), false));
                    }
                }
                self.incoming = Some(Incoming { id, parts });
            }
            Message::FileOffer { id, files } => self.file_offer(id, files)?,
            Message::Fetch { id } => self.serve_fetch(id)?,
            Message::FetchFailed { id, message } => self.file_failed(&id, message),
            Message::Chunk { id, kind, offset } => self.chunk(&id, kind, offset, &frame.data)?,
            Message::End { id, kind } => self.end(&id, kind)?,
            Message::Cancel { id } => {
                if self.send_job.as_ref().is_some_and(|job| job.id == id) {
                    self.cancel_send_job();
                }
                self.file_failed(&id, "the other PC cancelled the transfer".into());
            }
            Message::Ping => {}
        }
        Ok(())
    }

    fn chunk(&mut self, id: &str, kind: BlobKind, offset: u64, data: &[u8]) -> Result<(), String> {
        if kind == BlobKind::File {
            let Some(files) = &mut self.remote_files else {
                return Ok(());
            };
            if files.id != id {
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
                let _ = self.send(&Message::Cancel { id: id.to_owned() });
                self.file_failed(id, error.to_string());
                return Ok(());
            }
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
            return Ok(());
        }
        let Some(incoming) = &mut self.incoming else {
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

    fn end(&mut self, id: &str, kind: BlobKind) -> Result<(), String> {
        if kind == BlobKind::File {
            self.files_complete(id);
            return Ok(());
        }
        let Some(incoming) = &mut self.incoming else {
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
        if !incoming.parts.values().all(|(_, _, done)| *done) {
            return Ok(());
        }
        let mut parts = self.incoming.take().expect("checked above").parts;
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
        Ok(())
    }

    // -- files: receiver -------------------------------------------------------

    fn file_offer(&mut self, id: String, manifest: Manifest) -> Result<(), String> {
        validate_transfer_id(&id)?;
        manifest.validate()?;
        self.incoming = None;
        self.drop_remote_files("the other PC copied something new");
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
        self.remote_files = Some(RemoteFiles {
            id,
            manifest,
            state: FileState::Idle,
            waiters: Vec::new(),
        });
        Ok(())
    }

    /// An application pasted announced files.
    fn paste_request(&mut self, request: FetchRequest) {
        let connected = self.connected_peer();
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
        if !connected {
            let _ = request.reply.send(Err(FetchError::Failed(
                "the other PC is not connected".into(),
            )));
            self.notifier
                .notify("Sean Toolbox", "对方电脑未连接，无法获取文件");
            return;
        }
        let sink = match FileSink::create(&self.settings.cache_dir, &files.id, &files.manifest) {
            Ok(sink) => sink,
            Err(error) => {
                let _ = request
                    .reply
                    .send(Err(FetchError::Failed(error.to_string())));
                self.fail(format!("无法创建接收目录：{error}"));
                return;
            }
        };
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
        files.waiters.push(request.reply);
        set_status(&self.status, |status| {
            status.transfer = Some(Transfer {
                receiving: true,
                done: 0,
                total,
            });
        });
        if let Err(error) = self.send(&Message::Fetch { id: id.clone() }) {
            self.file_failed(&id, error);
        }
    }

    fn files_complete(&mut self, id: &str) {
        let Some(files) = self
            .remote_files
            .as_mut()
            .filter(|files| files.id == id && matches!(files.state, FileState::Receiving { .. }))
        else {
            return;
        };
        let FileState::Receiving {
            sink, announced, ..
        } = std::mem::replace(&mut files.state, FileState::Idle)
        else {
            return;
        };
        set_status(&self.status, |status| status.transfer = None);
        match sink.finish(&files.manifest) {
            Ok(paths) => {
                let dir = paths
                    .first()
                    .and_then(|path| path.parent())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.settings.cache_dir.clone());
                for waiter in files.waiters.drain(..) {
                    let _ = waiter.send(Ok(paths.clone()));
                }
                files.state = FileState::Ready { dir, paths };
                if announced {
                    self.notifier
                        .notify("Sean Toolbox", "文件已就绪，可以粘贴了");
                }
                set_status(&self.status, |status| {
                    status.last_received = Some(format!("Files {}", timestamp()));
                    status.received_count += 1;
                });
                self.cleanup();
            }
            Err(error) => {
                for waiter in files.waiters.drain(..) {
                    let _ = waiter.send(Err(FetchError::Failed(error.to_string())));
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
        if let FileState::Receiving { sink, .. } = state {
            sink.cancel();
        }
        for waiter in files.waiters.drain(..) {
            let _ = waiter.send(Err(FetchError::Failed(message.clone())));
        }
        if was_receiving {
            set_status(&self.status, |status| status.transfer = None);
            self.fail(format!("获取文件失败：{message}"));
        }
    }

    /// Forget announced files, cancelling a running transfer.
    fn drop_remote_files(&mut self, reason: &str) {
        let Some(mut files) = self.remote_files.take() else {
            return;
        };
        if let FileState::Receiving { sink, .. } =
            std::mem::replace(&mut files.state, FileState::Idle)
        {
            sink.cancel();
            let _ = self.send(&Message::Cancel {
                id: files.id.clone(),
            });
            set_status(&self.status, |status| status.transfer = None);
        }
        for waiter in files.waiters.drain(..) {
            let _ = waiter.send(Err(FetchError::Failed(reason.to_owned())));
        }
    }

    // -- files: sender ---------------------------------------------------------

    fn serve_fetch(&mut self, id: String) -> Result<(), String> {
        let Some(local) = self.local_files.as_ref().filter(|local| local.id == id) else {
            return self.send(&Message::FetchFailed {
                id,
                message: "a newer copy replaced these files".into(),
            });
        };
        if self.send_job.as_ref().is_some_and(|job| job.id == id) {
            return Ok(());
        }
        let connection = self.connection.as_ref().ok_or("not connected")?;
        let cancel = Arc::new(AtomicBool::new(false));
        let sender = FileSender {
            id: id.clone(),
            manifest: local.manifest.clone(),
            roots: local.roots.clone(),
            outbound: connection.outbound.clone(),
            cancel: cancel.clone(),
            status: self.status.clone(),
        };
        self.cancel_send_job();
        let events = self.events.clone();
        thread::spawn(move || {
            let id = sender.id.clone();
            let result = sender.run();
            let _ = events.send(Event::SendDone(id, result));
        });
        self.send_job = Some(SendJob { id, cancel });
        Ok(())
    }

    fn send_done(&mut self, id: String, outcome: SendOutcome) {
        let is_current = self.send_job.as_ref().is_some_and(|job| job.id == id);
        if !is_current {
            return;
        }
        self.send_job = None;
        set_status(&self.status, |status| {
            if status.transfer.is_some_and(|transfer| !transfer.receiving) {
                status.transfer = None;
            }
        });
        match outcome {
            SendOutcome::Completed => set_status(&self.status, |status| {
                status.last_sent = Some(format!("Files {}", timestamp()));
            }),
            SendOutcome::Cancelled => {}
            SendOutcome::Failed(error) => {
                let _ = self.send(&Message::FetchFailed {
                    id,
                    message: error.clone(),
                });
                self.set_error(error);
            }
        }
    }

    fn cancel_send_job(&mut self) {
        if let Some(job) = self.send_job.take() {
            job.cancel.store(true, Ordering::Release);
            if let Some(connection) = &self.connection {
                connection.outbound.wake_senders();
            }
            set_status(&self.status, |status| {
                if status.transfer.is_some_and(|transfer| !transfer.receiving) {
                    status.transfer = None;
                }
            });
        }
    }
}

/// Streams announced files to the peer on its own thread.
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
                    // Guard under `self.status` against `cancel_send_job()`
                    // setting `cancel = true` and clearing/replacing `transfer`.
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
