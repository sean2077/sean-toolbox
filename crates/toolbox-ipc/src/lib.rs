//! Current-user local transport for Recentry host/UI messages.
//!
//! Windows uses named pipes. Unix platforms use owner-only Unix-domain
//! sockets and verify the peer user where the operating system supports it.
//!
//! Each connection has one request/response owner. The synchronous handle must
//! not be cloned for concurrent reads and writes; doing so can deadlock.

use std::time::{Duration, Instant};

use serde::{Serialize, de::DeserializeOwned};

pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC is unsupported on this platform")]
    Unsupported,
    #[error("IPC server is shutting down")]
    Shutdown,
    #[error("invalid current-user endpoint: {0}")]
    InvalidEndpoint(String),
    #[error("message exceeds the IPC limit")]
    MessageTooLarge,
    #[error("{operation} failed with Windows error {code}")]
    Windows { operation: &'static str, code: u32 },
    #[error("{operation} failed: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("protocol encoding failed: {0}")]
    Protocol(#[from] serde_json::Error),
}

impl IpcError {
    /// True when `PipeServer::accept` was cancelled by a shutdown signal.
    pub fn is_shutdown(&self) -> bool {
        matches!(self, Self::Shutdown)
    }

    /// True for per-connection handshake/abort errors that must not stop the accept loop.
    pub fn is_transient_accept(&self) -> bool {
        match self {
            Self::InvalidEndpoint(_) => true,
            Self::Io { source, .. } => matches!(
                source.kind(),
                std::io::ErrorKind::Interrupted
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::WouldBlock
            ),
            // ERROR_BROKEN_PIPE (109), ERROR_NO_DATA (232), ERROR_PIPE_NOT_CONNECTED (233),
            // ERROR_OPERATION_ABORTED (995)
            Self::Windows { code, .. } => matches!(*code, 109 | 232 | 233 | 995),
            _ => false,
        }
    }

    /// True when no server was listening at the endpoint (distinct from a busy server or RPC timeout).
    pub fn is_unavailable(&self) -> bool {
        match self {
            Self::Io { operation, source }
                if matches!(*operation, "connect" | "connect Unix socket") =>
            {
                matches!(
                    source.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                )
            }
            // ERROR_FILE_NOT_FOUND (2)
            Self::Windows {
                operation: "CreateFileW",
                code: 2,
            } => true,
            _ => false,
        }
    }

    /// True when a bounded `connect` attempt failed because the endpoint was
    /// absent or temporarily busy, so a caller with a larger budget may retry.
    pub fn is_connect_retryable(&self) -> bool {
        self.is_unavailable()
            || matches!(
                self,
                Self::Io { operation, source }
                    if matches!(*operation, "connect" | "connect Unix socket")
                        && source.kind() == std::io::ErrorKind::TimedOut
            )
    }
}

pub fn current_user_endpoint(id: &str) -> Result<String, IpcError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(IpcError::InvalidEndpoint(
            "the id must contain 1-64 ASCII letters, digits, hyphens, or underscores".to_owned(),
        ));
    }

    #[cfg(windows)]
    {
        return Ok(format!(r"\\.\pipe\{id}-{}", platform::current_user_sid()?));
    }

    #[cfg(unix)]
    {
        use std::env;

        let uid = unsafe { libc::geteuid() };
        return resolve_unix_endpoint(
            id,
            uid,
            env::var_os("XDG_RUNTIME_DIR"),
            env::var_os("TMPDIR"),
            env::var_os("HOME"),
            cfg!(target_os = "macos"),
        );
    }

    #[allow(unreachable_code)]
    Err(IpcError::Unsupported)
}

#[cfg(unix)]
fn resolve_unix_endpoint(
    id: &str,
    uid: u32,
    xdg_runtime_dir: Option<std::ffi::OsString>,
    tmpdir: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    prefer_macos_tmpdir: bool,
) -> Result<String, IpcError> {
    use std::{
        fs,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
        path::PathBuf,
    };

    let socket_fits = |dir: &std::path::Path| -> Option<PathBuf> {
        let candidate = dir.join(format!("{id}.sock"));
        (candidate.as_os_str().as_bytes().len() <= 100).then_some(candidate)
    };

    let directory = if let Some(root) = xdg_runtime_dir
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        root.join("sean-toolbox")
    } else if prefer_macos_tmpdir {
        // On macOS, XDG_RUNTIME_DIR is unset and /tmp is world-writable; prefer
        // the per-user owner-only $TMPDIR (or ~/Library/Caches/SeanToolbox) when
        // the resulting socket path fits within the 100-byte Unix limit.
        let owner_only_dir = |candidate: PathBuf| -> Option<PathBuf> {
            let meta = fs::symlink_metadata(&candidate).ok()?;
            if !meta.file_type().is_symlink()
                && meta.is_dir()
                && meta.uid() == uid
                && meta.mode() & 0o077 == 0
            {
                let sub = candidate.join("sean-toolbox");
                socket_fits(&sub).map(|_| sub)
            } else {
                None
            }
        };
        tmpdir
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .and_then(owner_only_dir)
            .or_else(|| {
                home.map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .map(|h| h.join("Library/Caches/SeanToolbox"))
                    .filter(|dir| socket_fits(dir).is_some())
            })
            .unwrap_or_else(|| PathBuf::from("/tmp").join(format!("sean-toolbox-{uid}")))
    } else {
        PathBuf::from("/tmp").join(format!("sean-toolbox-{uid}"))
    };

    ensure_private_directory(&directory, uid)?;
    let endpoint = directory.join(format!("{id}.sock"));
    if endpoint.as_os_str().as_bytes().len() > 100 {
        return Err(IpcError::InvalidEndpoint(
            "the Unix socket path exceeds 100 bytes".to_owned(),
        ));
    }
    endpoint
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| IpcError::InvalidEndpoint("the Unix socket path is not valid UTF-8".into()))
}

#[cfg(unix)]
fn ensure_private_directory(path: &std::path::Path, uid: u32) -> Result<(), IpcError> {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    };

    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() || metadata.uid() != uid {
                return Err(IpcError::InvalidEndpoint(
                    "the runtime directory is not an owner-controlled directory".to_owned(),
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match fs::DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(IpcError::Io {
                        operation: "create runtime directory",
                        source,
                    });
                }
            }
            // A competing first-start thread may have created the path. Check
            // its type and owner before chmod, which would otherwise follow a symlink.
            let metadata = fs::symlink_metadata(path).map_err(|source| IpcError::Io {
                operation: "inspect created runtime directory",
                source,
            })?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() || metadata.uid() != uid {
                return Err(IpcError::InvalidEndpoint(
                    "the runtime directory is not owner-controlled".into(),
                ));
            }
        }
        Err(source) => {
            return Err(IpcError::Io {
                operation: "inspect runtime directory",
                source,
            });
        }
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|source| {
        IpcError::Io {
            operation: "secure runtime directory",
            source,
        }
    })?;
    let metadata = fs::symlink_metadata(path).map_err(|source| IpcError::Io {
        operation: "verify runtime directory",
        source,
    })?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
    {
        return Err(IpcError::InvalidEndpoint(
            "the runtime directory permissions are not owner-only".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
mod platform {
    use std::{
        cell::Cell,
        ffi::c_void,
        marker::PhantomData,
        mem::size_of,
        ptr::{null, null_mut},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    use serde::{Serialize, de::DeserializeOwned};
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING,
            ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
            LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
            PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
            WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
            },
            Threading::{
                CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent,
                WaitForMultipleObjects, WaitForSingleObject,
            },
        },
    };

    use super::{IpcError, MAX_MESSAGE_BYTES};

    struct Handle(HANDLE);
    // Owned Win32 handles can be transferred safely between threads.
    unsafe impl Send for Handle {}
    impl Handle {
        fn into_raw(self) -> HANDLE {
            let raw = self.0;
            std::mem::forget(self);
            raw
        }
    }
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct ShutdownEvent(HANDLE);
    // Win32 manual-reset events support concurrent SetEvent and WaitForMultipleObjects.
    unsafe impl Send for ShutdownEvent {}
    unsafe impl Sync for ShutdownEvent {}
    impl Drop for ShutdownEvent {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    #[derive(Clone)]
    pub struct ShutdownHandle {
        shutdown: Arc<AtomicBool>,
        event: Arc<ShutdownEvent>,
    }

    impl ShutdownHandle {
        pub fn trigger(&self) {
            self.shutdown.store(true, Ordering::Release);
            unsafe {
                SetEvent(self.event.0);
            }
        }
    }

    /// Query the process token, never USERNAME or another user-controlled
    /// environment variable. Different Windows users get different pipe names.
    pub(super) fn current_user_sid() -> Result<String, IpcError> {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(last_error("OpenProcessToken"));
        }
        let token = Handle(token);
        let mut bytes = 0;
        unsafe {
            GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut bytes);
        }
        if bytes < size_of::<TOKEN_USER>() as u32 {
            return Err(last_error("GetTokenInformation size"));
        }
        // A usize allocation is sufficiently aligned for TOKEN_USER and SID.
        let mut storage = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                storage.as_mut_ptr().cast(),
                bytes,
                &mut bytes,
            )
        } == 0
        {
            return Err(last_error("GetTokenInformation"));
        }
        let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
        let mut sid = null_mut();
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid) } == 0 {
            return Err(last_error("ConvertSidToStringSidW"));
        }
        // The conversion API guarantees a terminated, LocalAlloc-owned string.
        let mut length = 0;
        unsafe {
            while *sid.add(length) != 0 {
                length += 1;
            }
        }
        let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid, length) });
        unsafe {
            LocalFree(sid.cast());
        }
        Ok(value)
    }

    pub struct PipeServer {
        name: Vec<u16>,
        next_pipe: Mutex<Option<Handle>>,
        shutdown: Arc<AtomicBool>,
        shutdown_event: Arc<ShutdownEvent>,
    }

    pub struct PipeConnection {
        handle: HANDLE,
        timeout: Duration,
        poisoned: Cell<bool>,
        _not_sync: PhantomData<Cell<()>>,
    }
    // One connection has one owner; concurrent reads/writes remain prohibited
    // by !Sync. Every overlapped operation is completed/cancelled before return.
    unsafe impl Send for PipeConnection {}
    impl Drop for PipeConnection {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }

    struct SecurityDescriptor(PSECURITY_DESCRIPTOR);
    impl SecurityDescriptor {
        fn current_owner_only() -> Result<Self, IpcError> {
            let sid = current_user_sid()?;
            // An explicit token SID avoids OW resolving to the Administrators
            // group when an elevated process creates the pipe.
            let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
            let mut descriptor = null_mut();
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut(),
                )
            } == 0
            {
                Err(last_error("security descriptor"))
            } else {
                Ok(Self(descriptor))
            }
        }
        fn attributes(&mut self) -> SECURITY_ATTRIBUTES {
            SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.0.cast::<c_void>(),
                bInheritHandle: 0,
            }
        }
    }
    impl Drop for SecurityDescriptor {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0.cast());
            }
        }
    }

    /// A pending operation must retain its OVERLAPPED and transfer buffer until
    /// the kernel acknowledges completion. On timeout, cancellation is followed
    /// by GetOverlappedResult(wait=true) before either allocation is released.
    struct Operation {
        handle: HANDLE,
        event: Handle,
        state: Box<OVERLAPPED>,
        pending: bool,
    }
    impl Operation {
        fn new(handle: HANDLE) -> Result<Self, IpcError> {
            let event = unsafe { CreateEventW(null(), 1, 0, null()) };
            if event.is_null() {
                return Err(last_error("CreateEventW"));
            }
            let mut state: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
            state.hEvent = event;
            Ok(Self {
                handle,
                event: Handle(event),
                state,
                pending: false,
            })
        }
        fn complete(
            &mut self,
            immediate: bool,
            timeout: Option<Duration>,
            operation: &'static str,
        ) -> Result<u32, IpcError> {
            if !immediate {
                let code = unsafe { GetLastError() };
                if code != ERROR_IO_PENDING {
                    return Err(IpcError::Windows { operation, code });
                }
                self.pending = true;
                let milliseconds = timeout
                    .map(|t| t.as_millis().min(u128::from(INFINITE - 1)) as u32)
                    .unwrap_or(INFINITE);
                let waited = unsafe { WaitForSingleObject(self.event.0, milliseconds) };
                if waited == WAIT_TIMEOUT {
                    return Err(IpcError::Io {
                        operation,
                        source: std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "IPC operation timed out",
                        ),
                    });
                }
                if waited != WAIT_OBJECT_0 {
                    return Err(last_error("WaitForSingleObject"));
                }
            }
            let mut transferred = 0;
            if unsafe { GetOverlappedResult(self.handle, &*self.state, &mut transferred, 0) } == 0 {
                let code = unsafe { GetLastError() };
                if code != ERROR_IO_INCOMPLETE {
                    self.pending = false;
                }
                return Err(IpcError::Windows { operation, code });
            }
            self.pending = false;
            Ok(transferred)
        }
        fn complete_cancellable(
            &mut self,
            immediate: bool,
            shutdown_event: HANDLE,
            shutdown: &AtomicBool,
            operation: &'static str,
        ) -> Result<(), IpcError> {
            if !immediate {
                let code = unsafe { GetLastError() };
                if code != ERROR_IO_PENDING {
                    return Err(IpcError::Windows { operation, code });
                }
                self.pending = true;
                let handles = [self.event.0, shutdown_event];
                let waited = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if waited == WAIT_OBJECT_0 + 1 || shutdown.load(Ordering::Acquire) {
                    return Err(IpcError::Shutdown);
                }
                if waited != WAIT_OBJECT_0 {
                    return Err(last_error("WaitForMultipleObjects"));
                }
            }
            let mut transferred = 0;
            if unsafe { GetOverlappedResult(self.handle, &*self.state, &mut transferred, 0) } == 0 {
                let code = unsafe { GetLastError() };
                if code != ERROR_IO_INCOMPLETE {
                    self.pending = false;
                }
                return Err(IpcError::Windows { operation, code });
            }
            self.pending = false;
            Ok(())
        }
    }
    impl Drop for Operation {
        fn drop(&mut self) {
            if self.pending {
                unsafe {
                    CancelIoEx(self.handle, &*self.state);
                    let mut transferred = 0;
                    // Cancellation can race with success. Both results mean the
                    // kernel has finished using the OVERLAPPED and its buffer.
                    GetOverlappedResult(self.handle, &*self.state, &mut transferred, 1);
                }
            }
        }
    }

    fn validate_name(name: &str) -> Result<(), IpcError> {
        if !name.starts_with(r"\\.\pipe\") || name.len() > 240 || name.contains('\0') {
            Err(IpcError::InvalidEndpoint(
                "expected a local Windows named pipe of at most 240 bytes".into(),
            ))
        } else {
            Ok(())
        }
    }

    impl PipeServer {
        /// Claims the first named-pipe instance exclusively with
        /// `FILE_FLAG_FIRST_PIPE_INSTANCE`, rejecting duplicate servers on the
        /// same endpoint.
        pub fn bind(name: &str) -> Result<Self, IpcError> {
            validate_name(name)?;
            let event = unsafe { CreateEventW(null(), 1, 0, null()) };
            if event.is_null() {
                return Err(last_error("CreateEventW"));
            }
            let server = Self {
                name: wide(name),
                next_pipe: Mutex::new(None),
                shutdown: Arc::new(AtomicBool::new(false)),
                shutdown_event: Arc::new(ShutdownEvent(event)),
            };
            let first = server.create_instance(true)?;
            *server.next_pipe.lock().unwrap_or_else(|e| e.into_inner()) = Some(first);
            Ok(server)
        }

        pub fn shutdown_handle(&self) -> ShutdownHandle {
            ShutdownHandle {
                shutdown: self.shutdown.clone(),
                event: self.shutdown_event.clone(),
            }
        }

        fn create_instance(&self, first: bool) -> Result<Handle, IpcError> {
            let mut descriptor = SecurityDescriptor::current_owner_only()?;
            let attributes = descriptor.attributes();
            let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
            if first {
                open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
            }
            let handle = unsafe {
                CreateNamedPipeW(
                    self.name.as_ptr(),
                    open_mode,
                    PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    5_000,
                    &attributes,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(last_error("CreateNamedPipeW"))
            } else {
                Ok(Handle(handle))
            }
        }

        pub fn accept(&self) -> Result<PipeConnection, IpcError> {
            loop {
                if self.shutdown.load(Ordering::Acquire) {
                    return Err(IpcError::Shutdown);
                }
                let handle = match self
                    .next_pipe
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    Some(handle) => handle,
                    None => self.create_instance(false)?,
                };
                let raw = handle.0;
                let mut operation = Operation::new(raw)?;
                let connected = unsafe { ConnectNamedPipe(raw, &mut *operation.state) };
                let result = if connected == 0 && unsafe { GetLastError() } == ERROR_PIPE_CONNECTED
                {
                    Ok(())
                } else {
                    operation.complete_cancellable(
                        connected != 0,
                        self.shutdown_event.0,
                        &self.shutdown,
                        "ConnectNamedPipe",
                    )
                };
                drop(operation);
                match result {
                    Ok(()) => {
                        // Pre-create the next listening instance immediately so
                        // concurrent clients never see a zero-instance gap.
                        if !self.shutdown.load(Ordering::Acquire)
                            && let Ok(next) = self.create_instance(false)
                        {
                            *self.next_pipe.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
                        }
                        return Ok(PipeConnection {
                            handle: handle.into_raw(),
                            timeout: Duration::from_secs(5),
                            poisoned: Cell::new(false),
                            _not_sync: PhantomData,
                        });
                    }
                    Err(IpcError::Shutdown) => return Err(IpcError::Shutdown),
                    Err(error) if error.is_transient_accept() => continue,
                    Err(error) => return Err(error),
                }
            }
        }
    }

    impl PipeConnection {
        pub fn set_timeout(&mut self, timeout: Duration) {
            self.timeout = timeout.max(Duration::from_millis(1));
        }

        pub fn send<T: Serialize>(&self, message: &T) -> Result<(), IpcError> {
            let payload = serde_json::to_vec(message)?;
            if payload.len() > MAX_MESSAGE_BYTES {
                return Err(IpcError::MessageTooLarge);
            }
            let deadline = Instant::now() + self.timeout;
            self.write_all(&(payload.len() as u32).to_le_bytes(), deadline)?;
            self.write_all(&payload, deadline)
        }
        pub fn receive<T: DeserializeOwned>(&self) -> Result<T, IpcError> {
            let deadline = Instant::now() + self.timeout;
            let mut length = [0u8; 4];
            self.read_exact(&mut length, deadline)?;
            let length = u32::from_le_bytes(length) as usize;
            if length > MAX_MESSAGE_BYTES {
                self.poisoned.set(true);
                return Err(IpcError::MessageTooLarge);
            }
            let mut payload = vec![0u8; length];
            self.read_exact(&mut payload, deadline)?;
            Ok(serde_json::from_slice(&payload)?)
        }
        fn check_connection(&self) -> Result<(), IpcError> {
            if self.poisoned.get() {
                Err(IpcError::Io {
                    operation: "IPC connection",
                    source: std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "connection is unusable after an incomplete transfer",
                    ),
                })
            } else {
                Ok(())
            }
        }
        fn read_exact(&self, mut buffer: &mut [u8], deadline: Instant) -> Result<(), IpcError> {
            self.check_connection()?;
            while !buffer.is_empty() {
                let mut operation =
                    Operation::new(self.handle).inspect_err(|_| self.poisoned.set(true))?;
                let ok = unsafe {
                    ReadFile(
                        self.handle,
                        buffer.as_mut_ptr(),
                        buffer.len().min(u32::MAX as usize) as u32,
                        null_mut(),
                        &mut *operation.state,
                    )
                };
                let result = operation.complete(
                    ok != 0,
                    Some(deadline.saturating_duration_since(Instant::now())),
                    "ReadFile",
                );
                // Finish cancellation while the borrowed buffer is still alive.
                drop(operation);
                let read = result.inspect_err(|_| self.poisoned.set(true))?;
                if read == 0 {
                    self.poisoned.set(true);
                    return Err(IpcError::Io {
                        operation: "ReadFile",
                        source: std::io::Error::from(std::io::ErrorKind::UnexpectedEof),
                    });
                }
                buffer = &mut buffer[read as usize..];
            }
            Ok(())
        }
        fn write_all(&self, mut buffer: &[u8], deadline: Instant) -> Result<(), IpcError> {
            self.check_connection()?;
            while !buffer.is_empty() {
                let mut operation =
                    Operation::new(self.handle).inspect_err(|_| self.poisoned.set(true))?;
                let ok = unsafe {
                    WriteFile(
                        self.handle,
                        buffer.as_ptr(),
                        buffer.len().min(u32::MAX as usize) as u32,
                        null_mut(),
                        &mut *operation.state,
                    )
                };
                let result = operation.complete(
                    ok != 0,
                    Some(deadline.saturating_duration_since(Instant::now())),
                    "WriteFile",
                );
                drop(operation);
                let written = result.inspect_err(|_| self.poisoned.set(true))?;
                if written == 0 {
                    self.poisoned.set(true);
                    return Err(IpcError::Io {
                        operation: "WriteFile",
                        source: std::io::Error::from(std::io::ErrorKind::WriteZero),
                    });
                }
                buffer = &buffer[written as usize..];
            }
            Ok(())
        }
    }

    pub fn connect(name: &str, timeout_ms: u32) -> Result<PipeConnection, IpcError> {
        validate_name(name)?;
        let name = wide(name);
        let started = Instant::now();
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let mut backoff = Duration::from_millis(2);
        loop {
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    windows_sys::Win32::Foundation::GENERIC_READ
                        | windows_sys::Win32::Foundation::GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                return Ok(PipeConnection {
                    handle,
                    timeout: timeout.max(Duration::from_millis(1)),
                    poisoned: Cell::new(false),
                    _not_sync: PhantomData,
                });
            }
            let code = unsafe { GetLastError() };
            if code != ERROR_PIPE_BUSY && code != ERROR_FILE_NOT_FOUND {
                return Err(IpcError::Windows {
                    operation: "CreateFileW",
                    code,
                });
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                let (kind, message) = if code == ERROR_FILE_NOT_FOUND {
                    (
                        std::io::ErrorKind::NotFound,
                        "IPC endpoint is not available",
                    )
                } else {
                    (std::io::ErrorKind::TimedOut, "IPC connection timed out")
                };
                return Err(IpcError::Io {
                    operation: "connect",
                    source: std::io::Error::new(kind, message),
                });
            }
            if code == ERROR_PIPE_BUSY {
                let wait_ms = remaining.as_millis().min(50) as u32;
                unsafe {
                    WaitNamedPipeW(name.as_ptr(), wait_ms);
                }
            }
            thread::sleep(backoff.min(remaining));
            backoff = (backoff * 2).min(Duration::from_millis(25));
        }
    }
    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }
    fn last_error(operation: &'static str) -> IpcError {
        IpcError::Windows {
            operation,
            code: unsafe { GetLastError() },
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::{
        cell::Cell,
        fs,
        io::{Read, Write},
        marker::PhantomData,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::{
                ffi::OsStrExt,
                fs::{FileTypeExt, MetadataExt, PermissionsExt},
                net::{UnixListener, UnixStream},
            },
        },
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    use serde::{Serialize, de::DeserializeOwned};

    use super::{IpcError, MAX_MESSAGE_BYTES, ensure_private_directory};

    #[derive(Clone)]
    pub struct ShutdownHandle {
        shutdown: Arc<AtomicBool>,
        wake_write: Arc<Mutex<Option<OwnedFd>>>,
    }

    impl ShutdownHandle {
        pub fn trigger(&self) {
            self.shutdown.store(true, Ordering::Release);
            if let Some(fd) = self
                .wake_write
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
            {
                let byte = [1u8; 1];
                let _ = unsafe { libc::write(fd.as_raw_fd(), byte.as_ptr().cast(), 1) };
            }
        }
    }

    fn create_wake_pipe() -> Result<(OwnedFd, OwnedFd), IpcError> {
        let mut fds = [0 as libc::c_int; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(IpcError::Io {
                operation: "create wakeup pipe",
                source: std::io::Error::last_os_error(),
            });
        }
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags == -1
                || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } == -1
            {
                return Err(IpcError::Io {
                    operation: "configure wakeup pipe cloexec",
                    source: std::io::Error::last_os_error(),
                });
            }
            let status = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if status == -1
                || unsafe { libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK) } == -1
            {
                return Err(IpcError::Io {
                    operation: "configure wakeup pipe nonblocking",
                    source: std::io::Error::last_os_error(),
                });
            }
        }
        Ok((read_fd, write_fd))
    }

    pub struct PipeServer {
        listener: UnixListener,
        path: PathBuf,
        device: u64,
        inode: u64,
        shutdown: Arc<AtomicBool>,
        wake_read: OwnedFd,
        wake_write: Arc<Mutex<Option<OwnedFd>>>,
    }

    pub struct PipeConnection {
        stream: UnixStream,
        timeout: Duration,
        poisoned: Cell<bool>,
        _not_sync: PhantomData<Cell<()>>,
    }

    impl Drop for PipeServer {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            let _ = self
                .wake_write
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Ok(metadata) = fs::symlink_metadata(&self.path)
                && metadata.file_type().is_socket()
                && metadata.dev() == self.device
                && metadata.ino() == self.inode
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }

    impl PipeServer {
        pub fn bind(name: &str) -> Result<Self, IpcError> {
            let path = PathBuf::from(name);
            if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
                return Err(IpcError::InvalidEndpoint(
                    "a Unix endpoint must be an absolute path of at most 100 bytes".to_owned(),
                ));
            }
            let parent = path.parent().ok_or_else(|| {
                IpcError::InvalidEndpoint("the Unix endpoint has no parent directory".to_owned())
            })?;
            ensure_private_directory(parent, unsafe { libc::geteuid() })?;
            let listener = bind_listener(&path)?;
            let setup = (|| -> Result<(u64, u64, OwnedFd, OwnedFd), IpcError> {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(
                    |source| IpcError::Io {
                        operation: "secure Unix socket",
                        source,
                    },
                )?;
                let metadata = fs::symlink_metadata(&path).map_err(|source| IpcError::Io {
                    operation: "inspect Unix socket",
                    source,
                })?;
                if !metadata.file_type().is_socket()
                    || metadata.uid() != unsafe { libc::geteuid() }
                    || metadata.mode() & 0o077 != 0
                {
                    return Err(IpcError::InvalidEndpoint(
                        "the Unix socket is not owner-only".to_owned(),
                    ));
                }
                listener
                    .set_nonblocking(true)
                    .map_err(|source| IpcError::Io {
                        operation: "set Unix listener nonblocking",
                        source,
                    })?;
                let (wake_read, wake_write) = create_wake_pipe()?;
                Ok((metadata.dev(), metadata.ino(), wake_read, wake_write))
            })();
            let (device, inode, wake_read, wake_write) = match setup {
                Ok(values) => values,
                Err(error) => {
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
            };
            Ok(Self {
                listener,
                path,
                device,
                inode,
                shutdown: Arc::new(AtomicBool::new(false)),
                wake_read,
                wake_write: Arc::new(Mutex::new(Some(wake_write))),
            })
        }

        pub fn shutdown_handle(&self) -> ShutdownHandle {
            ShutdownHandle {
                shutdown: self.shutdown.clone(),
                wake_write: self.wake_write.clone(),
            }
        }

        pub fn accept(&self) -> Result<PipeConnection, IpcError> {
            loop {
                if self.shutdown.load(Ordering::Acquire) {
                    return Err(IpcError::Shutdown);
                }
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        if self.shutdown.load(Ordering::Acquire) {
                            return Err(IpcError::Shutdown);
                        }
                        // Per-connection peer/setup failures must not kill the accept loop.
                        if verify_peer(&stream).is_err() {
                            continue;
                        }
                        if stream.set_nonblocking(true).is_err() {
                            continue;
                        }
                        return Ok(PipeConnection {
                            stream,
                            timeout: Duration::from_secs(5),
                            poisoned: Cell::new(false),
                            _not_sync: PhantomData,
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        let mut fds = [
                            libc::pollfd {
                                fd: self.listener.as_raw_fd(),
                                events: libc::POLLIN,
                                revents: 0,
                            },
                            libc::pollfd {
                                fd: self.wake_read.as_raw_fd(),
                                events: libc::POLLIN,
                                revents: 0,
                            },
                        ];
                        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
                        if rc < 0 {
                            let err = std::io::Error::last_os_error();
                            if err.kind() == std::io::ErrorKind::Interrupted {
                                continue;
                            }
                            return Err(IpcError::Io {
                                operation: "poll Unix socket",
                                source: err,
                            });
                        }
                        if fds[1].revents != 0 && self.shutdown.load(Ordering::Acquire) {
                            return Err(IpcError::Shutdown);
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::Interrupted
                                | std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        continue;
                    }
                    Err(source) => {
                        return Err(IpcError::Io {
                            operation: "accept Unix socket",
                            source,
                        });
                    }
                }
            }
        }
    }

    impl PipeConnection {
        pub fn set_timeout(&mut self, timeout: Duration) {
            self.timeout = timeout.max(Duration::from_millis(1));
        }

        pub fn send<T: Serialize>(&self, message: &T) -> Result<(), IpcError> {
            let payload = serde_json::to_vec(message)?;
            if payload.len() > MAX_MESSAGE_BYTES {
                return Err(IpcError::MessageTooLarge);
            }
            let deadline = Instant::now() + self.timeout;
            self.write_all_deadline(&(payload.len() as u32).to_le_bytes(), deadline)?;
            self.write_all_deadline(&payload, deadline)
        }

        pub fn receive<T: DeserializeOwned>(&self) -> Result<T, IpcError> {
            let deadline = Instant::now() + self.timeout;
            let mut length = [0u8; 4];
            self.read_exact_deadline(&mut length, deadline, "read Unix socket frame")?;
            let length = u32::from_le_bytes(length) as usize;
            if length > MAX_MESSAGE_BYTES {
                self.poisoned.set(true);
                return Err(IpcError::MessageTooLarge);
            }
            let mut payload = vec![0u8; length];
            self.read_exact_deadline(&mut payload, deadline, "read Unix socket payload")?;
            Ok(serde_json::from_slice(&payload)?)
        }

        fn check_connection(&self) -> Result<(), IpcError> {
            if self.poisoned.get() {
                Err(IpcError::Io {
                    operation: "IPC connection",
                    source: std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "connection is unusable after an incomplete transfer",
                    ),
                })
            } else {
                Ok(())
            }
        }

        fn read_exact_deadline(
            &self,
            mut buffer: &mut [u8],
            deadline: Instant,
            operation: &'static str,
        ) -> Result<(), IpcError> {
            self.check_connection()?;
            let mut stream = &self.stream;
            while !buffer.is_empty() {
                match stream.read(buffer) {
                    Ok(0) => {
                        self.poisoned.set(true);
                        return Err(IpcError::Io {
                            operation,
                            source: std::io::Error::from(std::io::ErrorKind::UnexpectedEof),
                        });
                    }
                    Ok(n) => buffer = &mut buffer[n..],
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if let Err(err) =
                            poll_fd(self.stream.as_raw_fd(), libc::POLLIN, deadline, operation)
                        {
                            self.poisoned.set(true);
                            return Err(err);
                        }
                    }
                    Err(source) => {
                        self.poisoned.set(true);
                        return Err(IpcError::Io { operation, source });
                    }
                }
            }
            Ok(())
        }

        fn write_all_deadline(&self, mut buffer: &[u8], deadline: Instant) -> Result<(), IpcError> {
            self.check_connection()?;
            let mut stream = &self.stream;
            while !buffer.is_empty() {
                match stream.write(buffer) {
                    Ok(0) => {
                        self.poisoned.set(true);
                        return Err(IpcError::Io {
                            operation: "write Unix socket",
                            source: std::io::Error::from(std::io::ErrorKind::WriteZero),
                        });
                    }
                    Ok(n) => buffer = &buffer[n..],
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if let Err(err) = poll_fd(
                            self.stream.as_raw_fd(),
                            libc::POLLOUT,
                            deadline,
                            "write Unix socket",
                        ) {
                            self.poisoned.set(true);
                            return Err(err);
                        }
                    }
                    Err(source) => {
                        self.poisoned.set(true);
                        return Err(IpcError::Io {
                            operation: "write Unix socket",
                            source,
                        });
                    }
                }
            }
            Ok(())
        }
    }

    fn poll_fd(
        fd: libc::c_int,
        events: libc::c_short,
        deadline: Instant,
        operation: &'static str,
    ) -> Result<(), IpcError> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(IpcError::Io {
                    operation,
                    source: std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "IPC operation timed out",
                    ),
                });
            }
            let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            let mut pfd = libc::pollfd {
                fd,
                events,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc > 0 {
                return Ok(());
            }
            if rc == 0 {
                return Err(IpcError::Io {
                    operation,
                    source: std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "IPC operation timed out",
                    ),
                });
            }
            let source = std::io::Error::last_os_error();
            if source.kind() != std::io::ErrorKind::Interrupted {
                return Err(IpcError::Io { operation, source });
            }
        }
    }

    pub fn connect(name: &str, timeout_ms: u32) -> Result<PipeConnection, IpcError> {
        let path = Path::new(name);
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 100 {
            return Err(IpcError::InvalidEndpoint(
                "a Unix endpoint must be an absolute path of at most 100 bytes".to_owned(),
            ));
        }
        let started = Instant::now();
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let mut backoff = Duration::from_millis(2);
        loop {
            match verify_socket_path(path) {
                Ok(()) => {}
                Err(IpcError::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    let remaining = timeout.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        return Err(IpcError::Io {
                            operation: "connect Unix socket",
                            source: std::io::Error::new(
                                std::io::ErrorKind::NotFound,
                                "IPC endpoint is not available",
                            ),
                        });
                    }
                    thread::sleep(backoff.min(remaining));
                    backoff = (backoff * 2).min(Duration::from_millis(25));
                    continue;
                }
                Err(error) => return Err(error),
            }
            match UnixStream::connect(path) {
                Ok(stream) => {
                    verify_peer(&stream)?;
                    stream
                        .set_nonblocking(true)
                        .map_err(|source| IpcError::Io {
                            operation: "set Unix socket nonblocking",
                            source,
                        })?;
                    return Ok(PipeConnection {
                        stream,
                        timeout: timeout.max(Duration::from_millis(1)),
                        poisoned: Cell::new(false),
                        _not_sync: PhantomData,
                    });
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound
                            | std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    let remaining = timeout.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        let (kind, message) = if error.kind() == std::io::ErrorKind::WouldBlock {
                            (std::io::ErrorKind::TimedOut, "connection timed out")
                        } else {
                            (error.kind(), "IPC endpoint is not available")
                        };
                        return Err(IpcError::Io {
                            operation: "connect Unix socket",
                            source: std::io::Error::new(kind, message),
                        });
                    }
                    thread::sleep(backoff.min(remaining));
                    backoff = (backoff * 2).min(Duration::from_millis(25));
                }
                Err(source) => {
                    return Err(IpcError::Io {
                        operation: "connect Unix socket",
                        source,
                    });
                }
            }
        }
    }

    fn bind_listener(path: &Path) -> Result<UnixListener, IpcError> {
        match UnixListener::bind(path) {
            Ok(listener) => Ok(listener),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                recover_stale_endpoint(path)?;
                UnixListener::bind(path).map_err(|source| IpcError::Io {
                    operation: "bind Unix socket",
                    source,
                })
            }
            Err(source) => Err(IpcError::Io {
                operation: "bind Unix socket",
                source,
            }),
        }
    }

    fn recover_stale_endpoint(path: &Path) -> Result<(), IpcError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(IpcError::Io {
                    operation: "inspect occupied Unix endpoint",
                    source,
                });
            }
        };
        if metadata.file_type().is_symlink()
            || !metadata.file_type().is_socket()
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(IpcError::InvalidEndpoint(
                "the occupied Unix endpoint is not an owner-controlled socket".to_owned(),
            ));
        }
        match UnixStream::connect(path) {
            Ok(_) => Err(IpcError::Io {
                operation: "bind Unix socket",
                source: std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "another Recentry process owns the endpoint",
                ),
            }),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                ) =>
            {
                match fs::remove_file(path) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(source) => Err(IpcError::Io {
                        operation: "remove stale Unix socket",
                        source,
                    }),
                }
            }
            Err(source) => Err(IpcError::Io {
                operation: "probe occupied Unix endpoint",
                source,
            }),
        }
    }

    fn verify_socket_path(path: &Path) -> Result<(), IpcError> {
        let metadata = fs::symlink_metadata(path).map_err(|source| IpcError::Io {
            operation: "inspect Unix socket peer",
            source,
        })?;
        if metadata.file_type().is_symlink()
            || !metadata.file_type().is_socket()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err(IpcError::InvalidEndpoint(
                "the Unix socket peer is not owned exclusively by the current user".to_owned(),
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn verify_peer(stream: &UnixStream) -> Result<(), IpcError> {
        let mut credentials = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut length,
            )
        };
        if result != 0 {
            return Err(IpcError::Io {
                operation: "read Unix peer credentials",
                source: std::io::Error::last_os_error(),
            });
        }
        if credentials.uid != unsafe { libc::geteuid() } {
            return Err(IpcError::InvalidEndpoint(
                "the Unix socket peer belongs to another user".to_owned(),
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn verify_peer(stream: &UnixStream) -> Result<(), IpcError> {
        let mut uid = 0;
        let mut gid = 0;
        let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        if result != 0 {
            return Err(IpcError::Io {
                operation: "read Unix peer credentials",
                source: std::io::Error::last_os_error(),
            });
        }
        if uid != unsafe { libc::geteuid() } {
            return Err(IpcError::InvalidEndpoint(
                "the Unix socket peer belongs to another user".to_owned(),
            ));
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn verify_peer(_stream: &UnixStream) -> Result<(), IpcError> {
        Ok(())
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    use std::time::Duration;

    use serde::{Serialize, de::DeserializeOwned};

    use super::IpcError;

    #[derive(Clone)]
    pub struct ShutdownHandle;
    impl ShutdownHandle {
        pub fn trigger(&self) {}
    }

    pub struct PipeServer;
    pub struct PipeConnection;

    impl PipeServer {
        pub fn bind(_name: &str) -> Result<Self, IpcError> {
            Err(IpcError::Unsupported)
        }

        pub fn shutdown_handle(&self) -> ShutdownHandle {
            ShutdownHandle
        }

        pub fn accept(&self) -> Result<PipeConnection, IpcError> {
            Err(IpcError::Unsupported)
        }
    }

    impl PipeConnection {
        pub fn set_timeout(&mut self, _timeout: Duration) {}

        pub fn send<T: Serialize>(&self, _message: &T) -> Result<(), IpcError> {
            Err(IpcError::Unsupported)
        }

        pub fn receive<T: DeserializeOwned>(&self) -> Result<T, IpcError> {
            Err(IpcError::Unsupported)
        }
    }

    pub fn connect(_name: &str, _timeout_ms: u32) -> Result<PipeConnection, IpcError> {
        Err(IpcError::Unsupported)
    }
}

pub use platform::{PipeConnection, PipeServer, ShutdownHandle, connect};

pub type LocalConnection = PipeConnection;
pub type LocalServer = PipeServer;

pub fn connect_local(endpoint: &str, timeout_ms: u32) -> Result<LocalConnection, IpcError> {
    connect(endpoint, timeout_ms)
}

pub fn request<Req: Serialize, Resp: DeserializeOwned>(
    name: &str,
    request: &Req,
    timeout_ms: u32,
) -> Result<Resp, IpcError> {
    request_with_connect_timeout(name, request, timeout_ms, timeout_ms)
}

/// Send one request with a shorter connection budget while retaining a longer
/// overall budget for the RPC round-trip once connected.
pub fn request_with_connect_timeout<Req: Serialize, Resp: DeserializeOwned>(
    name: &str,
    request: &Req,
    connect_timeout_ms: u32,
    total_timeout_ms: u32,
) -> Result<Resp, IpcError> {
    let total = Duration::from_millis(u64::from(total_timeout_ms));
    let deadline = Instant::now() + total;
    let connect_ms = connect_timeout_ms.min(total_timeout_ms);
    let mut connection = connect(name, connect_ms)?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() && total_timeout_ms > 0 {
        return Err(IpcError::Io {
            operation: "IPC request",
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC request timed out"),
        });
    }
    connection.set_timeout(remaining.max(Duration::from_millis(1)));
    connection.send(request)?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() && total_timeout_ms > 0 {
        return Err(IpcError::Io {
            operation: "IPC request",
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC request timed out"),
        });
    }
    connection.set_timeout(remaining.max(Duration::from_millis(1)));
    connection.receive()
}

/// Default RPC timeout for local host commands.
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(5);

/// Extended RPC timeout for `HostCommand::Toggle`, which may wait up to
/// 10 seconds for a newly launched application window to appear.
pub const TOGGLE_RPC_TIMEOUT: Duration = Duration::from_secs(15);

/// Extended RPC timeout for long-running memo operations (Git sync, ZIP import/export, portal auth).
pub const MEMO_LONG_RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Return the bounded RPC timeout appropriate for `command`.
pub fn command_timeout(command: &toolbox_core::HostCommand) -> Duration {
    match command {
        toolbox_core::HostCommand::Toggle { .. } => TOGGLE_RPC_TIMEOUT,
        toolbox_core::HostCommand::Memo(
            toolbox_core::MemoCommand::SyncNow
            | toolbox_core::MemoCommand::AuthorizeAutoPaste
            | toolbox_core::MemoCommand::Import { .. }
            | toolbox_core::MemoCommand::Export { .. },
        ) => MEMO_LONG_RPC_TIMEOUT,
        _ => DEFAULT_RPC_TIMEOUT,
    }
}

/// Make a bounded local request to the resident host, preserving typed IPC errors.
/// Uses a short connect timeout so stopped-host probes and cold starts do not
/// stall, while preserving the command-appropriate RPC budget once connected.
pub fn call_result(command: toolbox_core::HostCommand) -> Result<toolbox_core::Response, IpcError> {
    let endpoint = current_user_endpoint(toolbox_core::HOST_ENDPOINT)?;
    let timeout_ms = command_timeout(&command)
        .as_millis()
        .min(u128::from(u32::MAX)) as u32;
    request_with_connect_timeout(
        &endpoint,
        &toolbox_core::Request::new(command),
        150,
        timeout_ms,
    )
}

/// Make a bounded local request to the resident host.
pub fn call(command: toolbox_core::HostCommand) -> Result<toolbox_core::Response, String> {
    call_result(command).map_err(|e| e.to_string())
}

#[cfg(all(test, windows))]
mod tests {
    use std::{process, thread};

    use crate::test_protocol::{HostCommand, HostResponse};

    use super::*;

    #[test]
    fn current_user_endpoint_is_validated_and_platform_scoped() {
        let sid = platform::current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"));
        assert_eq!(
            current_user_endpoint("sean-toolbox-host-v1").unwrap(),
            format!(r"\\.\pipe\sean-toolbox-host-v1-{sid}")
        );
        assert!(current_user_endpoint("../other-user").is_err());
        assert!(current_user_endpoint("").is_err());
    }

    #[test]
    fn local_transport_names_expose_the_platform_adapter() {
        let name = test_pipe("local-alias");
        let server = LocalServer::bind(&name).unwrap();
        let worker = thread::spawn(move || {
            let connection: LocalConnection = server.accept().unwrap();
            assert_eq!(
                connection.receive::<HostCommand>().unwrap(),
                HostCommand::Ping
            );
            connection.send(&HostResponse::Pong).unwrap();
        });
        let response = request::<_, HostResponse>(&name, &HostCommand::Ping, 5_000).unwrap();
        assert_eq!(response, HostResponse::Pong);
        worker.join().unwrap();
    }

    fn test_pipe(label: &str) -> String {
        current_user_endpoint(&format!("sean-toolbox-ipc-test-{}-{label}", process::id())).unwrap()
    }

    #[test]
    fn current_user_pipe_round_trips_a_protocol_message() {
        let name = test_pipe("roundtrip");
        let server = PipeServer::bind(&name).unwrap();
        let worker = thread::spawn(move || {
            let connection = server.accept().unwrap();
            assert_eq!(
                connection.receive::<HostCommand>().unwrap(),
                HostCommand::Ping
            );
            connection.send(&HostResponse::Pong).unwrap();
        });
        let response = request::<_, HostResponse>(&name, &HostCommand::Ping, 5_000).unwrap();
        assert_eq!(response, HostResponse::Pong);
        worker.join().unwrap();
    }

    #[test]
    fn duplicate_pipe_bind_is_rejected_and_shutdown_cancels_accept() {
        let name = test_pipe("exclusive-shutdown");
        let server = PipeServer::bind(&name).unwrap();
        assert!(PipeServer::bind(&name).is_err());
        let shutdown = server.shutdown_handle();
        let worker = thread::spawn(move || server.accept());
        thread::sleep(Duration::from_millis(30));
        shutdown.trigger();
        assert!(matches!(worker.join().unwrap(), Err(IpcError::Shutdown)));
    }

    #[test]
    fn transport_rejects_oversized_messages_before_writing() {
        let name = test_pipe("oversized");
        let server = PipeServer::bind(&name).unwrap();
        let worker = thread::spawn(move || {
            let connection = server.accept().unwrap();
            assert!(matches!(
                connection.send(&"x".repeat(MAX_MESSAGE_BYTES + 1)),
                Err(IpcError::MessageTooLarge)
            ));
        });
        let _client = connect(&name, 5_000).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn client_read_timeout_cancels_pending_io_and_poisoned_connection_is_rejected() {
        use std::{
            sync::mpsc,
            time::{Duration, Instant},
        };
        let name = test_pipe("read-timeout");
        let server = PipeServer::bind(&name).unwrap();
        let (release, wait) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _connection = server.accept().unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        let client = connect(&name, 150).unwrap();
        let started = Instant::now();
        let error = client.receive::<HostResponse>().unwrap_err();
        assert!(
            matches!(error, IpcError::Io { source, .. } if source.kind() == std::io::ErrorKind::TimedOut)
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "read must be bounded"
        );
        assert!(
            matches!(client.receive::<HostResponse>(), Err(IpcError::Io { source, .. }) if source.kind() == std::io::ErrorKind::BrokenPipe)
        );
        release.send(()).unwrap();
        worker.join().unwrap();
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use std::{
        ffi::OsString,
        fs,
        io::Write,
        os::unix::{
            ffi::OsStringExt,
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        path::Path,
        process, thread,
        time::{Duration, Instant},
    };

    use crate::test_protocol::{HostCommand, HostResponse};

    use super::*;

    #[test]
    fn concurrent_runtime_creation_stays_owner_only_and_rejects_symlinks() {
        use std::{
            sync::{Arc, Barrier},
            time::{SystemTime, UNIX_EPOCH},
        };
        let path = std::env::temp_dir().join(format!(
            "sean-toolbox-dir-test-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let barrier = Arc::new(Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    ensure_private_directory(&path, unsafe { libc::geteuid() }).unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let link = path.with_extension("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(ensure_private_directory(&link, unsafe { libc::geteuid() }).is_err());
        fs::remove_file(link).unwrap();
        fs::remove_dir(path).unwrap();
    }

    fn test_endpoint(label: &str) -> String {
        current_user_endpoint(&format!("sean-toolbox-ipc-{}-{label}", process::id())).unwrap()
    }

    #[test]
    fn owner_only_socket_round_trips_and_is_removed_on_drop() {
        let endpoint = test_endpoint("roundtrip");
        let server = LocalServer::bind(&endpoint).unwrap();
        assert_eq!(
            fs::metadata(Path::new(&endpoint))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let worker = thread::spawn(move || {
            let connection = server.accept().unwrap();
            assert_eq!(
                connection.receive::<HostCommand>().unwrap(),
                HostCommand::Ping
            );
            connection.send(&HostResponse::Pong).unwrap();
        });
        let response = request::<_, HostResponse>(&endpoint, &HostCommand::Ping, 5_000).unwrap();
        assert_eq!(response, HostResponse::Pong);
        worker.join().unwrap();
        assert!(!Path::new(&endpoint).exists());
    }

    #[test]
    fn shutdown_handle_unblocks_accept_deterministically() {
        let endpoint = test_endpoint("shutdown");
        let server = LocalServer::bind(&endpoint).unwrap();
        let shutdown = server.shutdown_handle();
        let worker = thread::spawn(move || server.accept());
        thread::sleep(Duration::from_millis(25));
        shutdown.trigger();
        let result = worker.join().unwrap();
        assert!(matches!(result, Err(IpcError::Shutdown)));
        assert!(!Path::new(&endpoint).exists());
    }

    #[test]
    fn slow_drip_peer_hits_overall_deadline_and_poisons_connection() {
        let endpoint = test_endpoint("slow-drip");
        let server = LocalServer::bind(&endpoint).unwrap();
        let server_thread = thread::spawn(move || {
            let mut conn = server.accept().unwrap();
            conn.set_timeout(Duration::from_millis(120));
            let started = Instant::now();
            let err = conn.receive::<HostCommand>().unwrap_err();
            let elapsed = started.elapsed();
            assert!(
                matches!(err, IpcError::Io { ref source, .. } if source.kind() == std::io::ErrorKind::TimedOut),
                "expected timeout, got {err:?}"
            );
            assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
            // Subsequent read on poisoned connection must fail immediately with BrokenPipe.
            assert!(
                matches!(conn.receive::<HostCommand>(), Err(IpcError::Io { source, .. }) if source.kind() == std::io::ErrorKind::BrokenPipe)
            );
        });
        let mut raw = UnixStream::connect(&endpoint).unwrap();
        // Send 1 byte every 40ms across a 4-byte frame header + payload (>120ms total).
        for byte in [10u8, 0, 0, 0, b'x', b'x'] {
            if raw.write_all(&[byte]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
        server_thread.join().unwrap();
    }

    #[test]
    fn macos_prefers_owner_only_tmpdir_and_non_utf8_runtime_dir_is_rejected() {
        let uid = unsafe { libc::geteuid() };
        // Keep the test dir short so macOS runners (where `std::env::temp_dir()` is
        // `/var/folders/.../T/`) stay within the Unix `sun_path` limit.
        let temp = Path::new("/tmp").join(format!("st-mac-{}", process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir(&temp).unwrap();
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o700)).unwrap();
        let endpoint = resolve_unix_endpoint(
            "test-ep",
            uid,
            None,
            Some(temp.as_os_str().to_owned()),
            None,
            true,
        )
        .unwrap();
        assert!(endpoint.starts_with(temp.to_str().unwrap()));
        let _ = fs::remove_dir_all(&temp);

        let invalid = OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff, b'x']);
        let err = resolve_unix_endpoint("test-ep", uid, Some(invalid), None, None, false);
        assert!(err.is_err());
    }

    #[test]
    fn stale_owner_socket_is_recovered_but_active_socket_is_rejected() {
        let endpoint = test_endpoint("stale");
        let stale = UnixListener::bind(&endpoint).unwrap();
        drop(stale);
        assert!(Path::new(&endpoint).exists());

        let server = LocalServer::bind(&endpoint).unwrap();
        assert!(LocalServer::bind(&endpoint).is_err());
        drop(server);
        assert!(!Path::new(&endpoint).exists());
    }

    #[test]
    fn unix_transport_rejects_relative_and_oversized_messages() {
        assert!(LocalServer::bind("relative.sock").is_err());
        let endpoint = test_endpoint("oversized");
        let server = LocalServer::bind(&endpoint).unwrap();
        let worker = thread::spawn(move || {
            let connection = server.accept().unwrap();
            assert!(matches!(
                connection.send(&"x".repeat(MAX_MESSAGE_BYTES + 1)),
                Err(IpcError::MessageTooLarge)
            ));
        });
        let _connection = connect_local(&endpoint, 5_000).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn unavailable_endpoint_is_distinct_from_rpc_timeout_and_fails_promptly() {
        let missing = test_endpoint("missing-unavailable");
        let started = Instant::now();
        let err = request_with_connect_timeout::<_, HostResponse>(
            &missing,
            &HostCommand::Ping,
            150,
            5_000,
        )
        .unwrap_err();
        assert!(err.is_unavailable(), "expected unavailable, got {err:?}");
        assert!(
            err.is_connect_retryable(),
            "missing endpoint should remain retryable for bounded connect loops"
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "missing endpoint stalled for {:?}",
            started.elapsed()
        );

        let endpoint = test_endpoint("rpc-timeout");
        let server = LocalServer::bind(&endpoint).unwrap();
        let worker = thread::spawn(move || {
            let _conn = server.accept().unwrap();
            thread::sleep(Duration::from_millis(200));
        });
        let err = request::<_, HostResponse>(&endpoint, &HostCommand::Ping, 60).unwrap_err();
        assert!(
            !err.is_unavailable(),
            "RPC timeout must not look unavailable: {err:?}"
        );
        assert!(!err.is_connect_retryable());
        worker.join().unwrap();
    }

    #[test]
    fn slow_rpc_succeeds_when_total_budget_exceeds_short_connect_timeout() {
        let endpoint = test_endpoint("slow-rpc-budget");
        let server = LocalServer::bind(&endpoint).unwrap();
        let worker = thread::spawn(move || {
            let conn = server.accept().unwrap();
            assert_eq!(conn.receive::<HostCommand>().unwrap(), HostCommand::Ping);
            thread::sleep(Duration::from_millis(220));
            conn.send(&HostResponse::Pong).unwrap();
        });
        let response = request_with_connect_timeout::<_, HostResponse>(
            &endpoint,
            &HostCommand::Ping,
            100,
            1_500,
        )
        .unwrap();
        assert_eq!(response, HostResponse::Pong);
        worker.join().unwrap();
    }
}

#[cfg(test)]
mod command_timeout_tests {
    use super::*;

    #[test]
    fn toggle_gets_extended_rpc_timeout_while_other_commands_stay_at_default() {
        assert_eq!(
            command_timeout(&toolbox_core::HostCommand::Toggle {
                id: "vscode".into()
            }),
            Duration::from_secs(15)
        );
        assert_eq!(
            command_timeout(&toolbox_core::HostCommand::Ping),
            Duration::from_secs(5)
        );
        assert_eq!(
            command_timeout(&toolbox_core::HostCommand::Status),
            Duration::from_secs(5)
        );
        assert_eq!(
            command_timeout(&toolbox_core::HostCommand::Quit),
            Duration::from_secs(5)
        );
    }
}

#[cfg(test)]
mod test_protocol {
    use serde::{Deserialize, Serialize};
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    pub enum HostCommand {
        Ping,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    pub enum HostResponse {
        Pong,
    }
}
