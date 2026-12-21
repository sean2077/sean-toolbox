//! Noise NNpsk0 transport and the pre-shared key file (`link.key`).

use rand::RngCore;
use snow::{Builder, TransportState, params::NoiseParams};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::TcpStream,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

pub const KEY_BYTES: usize = 32;
pub const MAX_TRANSPORT_CIPHERTEXT: usize = 65535;
/// `Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s` empty-payload handshake messages are
/// strictly 48 bytes; cap inbound handshake frames well below 64 KiB so
/// unauthenticated peers cannot hold handshake slots with 64 KiB trickle frames.
pub const MAX_HANDSHAKE_MESSAGE: usize = 256;
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum CryptoError {
    Io(std::io::Error),
    Noise(snow::Error),
    InvalidKey(&'static str),
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O: {error}"),
            Self::Noise(error) => write!(f, "Noise: {error}"),
            Self::InvalidKey(reason) => write!(f, "invalid key: {reason}"),
        }
    }
}

impl std::error::Error for CryptoError {}

impl From<std::io::Error> for CryptoError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<snow::Error> for CryptoError {
    fn from(error: snow::Error) -> Self {
        Self::Noise(error)
    }
}

fn params() -> NoiseParams {
    "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s"
        .parse()
        .expect("built-in Noise pattern")
}

pub fn generate_key() -> [u8; KEY_BYTES] {
    let mut key = [0u8; KEY_BYTES];
    rand::rng().fill_bytes(&mut key);
    key
}

pub fn read_key(path: &Path) -> Result<[u8; KEY_BYTES], CryptoError> {
    let bytes = fs::read(path)?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| CryptoError::InvalidKey("expected 32 bytes"))
}

pub fn write_key(path: &Path, key: &[u8; KEY_BYTES]) -> Result<(), CryptoError> {
    write_key_impl(path, key, false)
}

pub fn write_key_force(path: &Path, key: &[u8; KEY_BYTES]) -> Result<(), CryptoError> {
    write_key_impl(path, key, true)
}

fn write_key_impl(path: &Path, key: &[u8; KEY_BYTES], overwrite: bool) -> Result<(), CryptoError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    if overwrite {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    file.write_all(key)?;
    file.sync_all()?;
    Ok(())
}

pub struct Session {
    transport: TransportState,
}

impl Session {
    pub fn initiator(stream: &mut TcpStream, psk: &[u8; KEY_BYTES]) -> Result<Self, CryptoError> {
        Self::initiator_with_deadline(stream, psk, Instant::now() + DEFAULT_HANDSHAKE_TIMEOUT)
    }

    pub fn initiator_with_deadline(
        stream: &mut TcpStream,
        psk: &[u8; KEY_BYTES],
        deadline: Instant,
    ) -> Result<Self, CryptoError> {
        let mut handshake = Builder::new(params()).psk(0, psk).build_initiator()?;
        let mut buffer = vec![0u8; MAX_HANDSHAKE_MESSAGE];
        let len = handshake.write_message(&[], &mut buffer)?;
        write_handshake_deadline(stream, &buffer[..len], deadline)?;
        let message = read_handshake_deadline(stream, deadline)?;
        handshake.read_message(&message, &mut buffer)?;
        Ok(Self {
            transport: handshake.into_transport_mode()?,
        })
    }

    pub fn responder(stream: &mut TcpStream, psk: &[u8; KEY_BYTES]) -> Result<Self, CryptoError> {
        Self::responder_with_deadline(stream, psk, Instant::now() + DEFAULT_HANDSHAKE_TIMEOUT)
    }

    pub fn responder_with_deadline(
        stream: &mut TcpStream,
        psk: &[u8; KEY_BYTES],
        deadline: Instant,
    ) -> Result<Self, CryptoError> {
        let mut handshake = Builder::new(params()).psk(0, psk).build_responder()?;
        let message = read_handshake_deadline(stream, deadline)?;
        let mut buffer = vec![0u8; MAX_HANDSHAKE_MESSAGE];
        handshake.read_message(&message, &mut buffer)?;
        let len = handshake.write_message(&[], &mut buffer)?;
        write_handshake_deadline(stream, &buffer[..len], deadline)?;
        Ok(Self {
            transport: handshake.into_transport_mode()?,
        })
    }

    pub fn send(&mut self, stream: &mut TcpStream, plaintext: &[u8]) -> Result<(), CryptoError> {
        let ciphertext = self.seal(plaintext)?;
        let len = u16::try_from(ciphertext.len())
            .map_err(|_| CryptoError::InvalidKey("ciphertext too large"))?;
        let mut packet = Vec::with_capacity(2 + ciphertext.len());
        packet.extend_from_slice(&len.to_be_bytes());
        packet.extend_from_slice(&ciphertext);
        stream.write_all(&packet)?;
        stream.flush()?;
        Ok(())
    }

    pub fn receive(&mut self, stream: &mut TcpStream) -> Result<Vec<u8>, CryptoError> {
        let mut length = [0u8; 2];
        stream.read_exact(&mut length)?;
        let length = u16::from_be_bytes(length) as usize;
        if !(16..=MAX_TRANSPORT_CIPHERTEXT).contains(&length) {
            return Err(CryptoError::InvalidKey("invalid ciphertext length"));
        }
        let mut ciphertext = vec![0u8; length];
        stream.read_exact(&mut ciphertext)?;
        self.open(&ciphertext)
    }

    /// Encrypt one transport message. The caller owns the outer length prefix.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if plaintext.len() + 16 > MAX_TRANSPORT_CIPHERTEXT {
            return Err(CryptoError::InvalidKey("transport frame too large"));
        }
        let mut ciphertext = vec![0u8; plaintext.len() + 16];
        let len = self.transport.write_message(plaintext, &mut ciphertext)?;
        ciphertext.truncate(len);
        Ok(ciphertext)
    }

    /// Encrypt one transport message directly into caller-provided `out` (zero allocation).
    pub fn seal_into(&mut self, plaintext: &[u8], out: &mut [u8]) -> Result<usize, CryptoError> {
        let needed = plaintext.len() + 16;
        if needed > MAX_TRANSPORT_CIPHERTEXT || out.len() < needed {
            return Err(CryptoError::InvalidKey("transport frame too large"));
        }
        Ok(self.transport.write_message(plaintext, out)?)
    }

    /// Decrypt one transport message.
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if ciphertext.len() < 16 || ciphertext.len() > MAX_TRANSPORT_CIPHERTEXT {
            return Err(CryptoError::InvalidKey("invalid ciphertext length"));
        }
        let mut plaintext = vec![0u8; ciphertext.len() - 16];
        let len = self.transport.read_message(ciphertext, &mut plaintext)?;
        plaintext.truncate(len);
        Ok(plaintext)
    }

    /// Decrypt one transport message directly into caller-provided `out` (zero allocation).
    pub fn open_into(&mut self, ciphertext: &[u8], out: &mut [u8]) -> Result<usize, CryptoError> {
        if ciphertext.len() < 16 || ciphertext.len() > MAX_TRANSPORT_CIPHERTEXT {
            return Err(CryptoError::InvalidKey("invalid ciphertext length"));
        }
        let needed = ciphertext.len() - 16;
        if out.len() < needed {
            return Err(CryptoError::InvalidKey("plaintext buffer too small"));
        }
        Ok(self.transport.read_message(ciphertext, out)?)
    }
}

/// Enable `TCP_NODELAY` and complete the Noise NNpsk0 handshake with default timeout.
pub fn handshake(
    stream: TcpStream,
    initiator: bool,
    key: &[u8; KEY_BYTES],
) -> Result<(TcpStream, Session), String> {
    handshake_with_deadline(
        stream,
        initiator,
        key,
        Instant::now() + DEFAULT_HANDSHAKE_TIMEOUT,
    )
}

/// Enable `TCP_NODELAY` and complete the Noise NNpsk0 handshake under `deadline`.
pub fn handshake_with_deadline(
    mut stream: TcpStream,
    initiator: bool,
    key: &[u8; KEY_BYTES],
    deadline: Instant,
) -> Result<(TcpStream, Session), String> {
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

/// Encrypt and send one length-prefixed Noise transport packet in a single write.
pub fn write_packet(
    stream: &mut TcpStream,
    session: &Mutex<Session>,
    plaintext: &[u8],
) -> Result<(), String> {
    write_packet_fast(stream, session, plaintext)
}

/// Zero-allocation fast path for small length-prefixed Noise packets (≤ 1000 bytes).
pub fn write_packet_fast(
    stream: &mut TcpStream,
    session: &Mutex<Session>,
    plaintext: &[u8],
) -> Result<(), String> {
    if plaintext.len() + 18 <= 1024 {
        let mut stack_buf = [0u8; 1024];
        let cipher_len = session
            .lock()
            .unwrap()
            .seal_into(plaintext, &mut stack_buf[2..])
            .map_err(|error| error.to_string())?;
        let len = u16::try_from(cipher_len).map_err(|_| "ciphertext too large")?;
        stack_buf[..2].copy_from_slice(&len.to_be_bytes());
        return stream
            .write_all(&stack_buf[..2 + cipher_len])
            .map_err(|error| format!("write: {error}"));
    }
    let cipher = session
        .lock()
        .unwrap()
        .seal(plaintext)
        .map_err(|error| error.to_string())?;
    let len = u16::try_from(cipher.len()).map_err(|_| "ciphertext too large")?;
    let mut packet = Vec::with_capacity(2 + cipher.len());
    packet.extend_from_slice(&len.to_be_bytes());
    packet.extend_from_slice(&cipher);
    stream
        .write_all(&packet)
        .map_err(|error| format!("write: {error}"))
}

/// Read and decrypt one Noise transport packet from a buffered reader into `out`,
/// avoiding per-packet heap allocations on small hot-path messages.
pub fn read_packet_buffered<R: Read>(
    reader: &mut R,
    session: &Mutex<Session>,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    fn map_err(error: std::io::Error) -> String {
        match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "peer silent".to_string(),
            ErrorKind::UnexpectedEof => "peer closed the connection".to_string(),
            _ => format!("read: {error}"),
        }
    }
    let mut length = [0u8; 2];
    reader.read_exact(&mut length).map_err(map_err)?;
    let length = u16::from_be_bytes(length) as usize;
    if length < 16 {
        return Err("invalid transport frame length".into());
    }
    let plain_cap = length - 16;
    if length <= 1024 {
        let mut cipher = [0u8; 1024];
        reader.read_exact(&mut cipher[..length]).map_err(map_err)?;
        out.resize(plain_cap, 0);
        let n = session
            .lock()
            .unwrap()
            .open_into(&cipher[..length], out)
            .map_err(|error| error.to_string())?;
        out.truncate(n);
        return Ok(());
    }
    let mut cipher = vec![0u8; length];
    reader.read_exact(&mut cipher).map_err(map_err)?;
    out.resize(plain_cap, 0);
    let n = session
        .lock()
        .unwrap()
        .open_into(&cipher, out)
        .map_err(|error| error.to_string())?;
    out.truncate(n);
    Ok(())
}

/// Read and decrypt one Noise transport packet.
pub fn read_packet(stream: &mut TcpStream, session: &Mutex<Session>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    read_packet_buffered(stream, session, &mut out)?;
    Ok(out)
}

/// Read and decrypt one Noise transport packet under an overall deadline.
pub fn read_packet_deadline(
    stream: &mut TcpStream,
    session: &Mutex<Session>,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    fn map_err(error: std::io::Error) -> String {
        match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "handshake timed out".to_string(),
            ErrorKind::UnexpectedEof => "peer closed the connection".to_string(),
            _ => format!("read: {error}"),
        }
    }
    let mut length = [0u8; 2];
    read_exact_deadline(stream, &mut length, deadline).map_err(map_err)?;
    let length = u16::from_be_bytes(length) as usize;
    if length < 16 {
        return Err("invalid transport frame length".into());
    }
    let mut cipher = vec![0u8; length];
    read_exact_deadline(stream, &mut cipher, deadline).map_err(map_err)?;
    session
        .lock()
        .unwrap()
        .open(&cipher)
        .map_err(|error| error.to_string())
}

fn remaining_budget(deadline: Instant) -> Result<Duration, std::io::Error> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(std::io::Error::new(
            ErrorKind::TimedOut,
            "handshake deadline exceeded",
        ));
    }
    Ok(remaining)
}

/// Read `buffer.len()` bytes from `stream` under a strict overall `deadline`,
/// updating `SO_RCVTIMEO` on every read so slow-drip peers cannot reset it.
pub fn read_exact_deadline(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    deadline: Instant,
) -> Result<(), std::io::Error> {
    let mut offset = 0;
    while offset < buffer.len() {
        let remaining = remaining_budget(deadline)?;
        stream.set_read_timeout(Some(remaining))?;
        match stream.read(&mut buffer[offset..]) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "peer closed the connection",
                ));
            }
            Ok(count) => offset += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn write_all_deadline(
    stream: &mut TcpStream,
    bytes: &[u8],
    deadline: Instant,
) -> Result<(), std::io::Error> {
    let mut offset = 0;
    while offset < bytes.len() {
        let remaining = remaining_budget(deadline)?;
        stream.set_write_timeout(Some(remaining))?;
        match stream.write(&bytes[offset..]) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "failed to write handshake bytes",
                ));
            }
            Ok(count) => offset += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn write_handshake_deadline(
    stream: &mut TcpStream,
    message: &[u8],
    deadline: Instant,
) -> Result<(), CryptoError> {
    if message.len() > MAX_HANDSHAKE_MESSAGE {
        return Err(CryptoError::InvalidKey("handshake message too large"));
    }
    let length = u16::try_from(message.len())
        .map_err(|_| CryptoError::InvalidKey("handshake message too large"))?;
    let mut packet = Vec::with_capacity(2 + message.len());
    packet.extend_from_slice(&length.to_be_bytes());
    packet.extend_from_slice(message);
    write_all_deadline(stream, &packet, deadline)?;
    stream.flush()?;
    Ok(())
}

fn read_handshake_deadline(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<Vec<u8>, CryptoError> {
    let mut length = [0u8; 2];
    read_exact_deadline(stream, &mut length, deadline)?;
    let length = u16::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_HANDSHAKE_MESSAGE {
        return Err(CryptoError::InvalidKey("invalid handshake message length"));
    }
    let mut message = vec![0u8; length];
    read_exact_deadline(stream, &mut message, deadline)?;
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn stream_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = thread::spawn(move || TcpStream::connect(address).unwrap());
        let (server, _) = listener.accept().unwrap();
        let client = client.join().unwrap();
        (client, server)
    }

    #[test]
    fn key_file_round_trips_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link.key");
        let key = generate_key();
        write_key(&path, &key).unwrap();
        assert_eq!(read_key(&path).unwrap(), key);
        assert!(write_key(&path, &key).is_err());
        let key2 = generate_key();
        write_key_force(&path, &key2).unwrap();
        assert_eq!(read_key(&path).unwrap(), key2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn noise_handshake_and_message_round_trip() {
        let key = generate_key();
        let (mut client, mut server) = stream_pair();
        let server_thread = thread::spawn(move || {
            let mut session = Session::responder(&mut server, &key).unwrap();
            let message = session.receive(&mut server).unwrap();
            assert_eq!(message, b"hello");
            session.send(&mut server, b"world").unwrap();
        });
        let mut session = Session::initiator(&mut client, &key).unwrap();
        session.send(&mut client, b"hello").unwrap();
        assert_eq!(session.receive(&mut client).unwrap(), b"world");
        server_thread.join().unwrap();
    }

    #[test]
    fn wrong_key_is_rejected() {
        let key = generate_key();
        let other = generate_key();
        let (mut client, mut server) = stream_pair();
        let server_thread = thread::spawn(move || {
            let _ = Session::responder(&mut server, &other);
        });
        assert!(Session::initiator(&mut client, &key).is_err());
        server_thread.join().unwrap();
    }

    #[test]
    fn oversized_or_zero_handshake_length_is_rejected_immediately() {
        let key = generate_key();
        for bad_len in [0u16, (MAX_HANDSHAKE_MESSAGE + 1) as u16, u16::MAX] {
            let (mut client, mut server) = stream_pair();
            client.write_all(&bad_len.to_be_bytes()).unwrap();
            let err = Session::responder_with_deadline(
                &mut server,
                &key,
                Instant::now() + Duration::from_secs(2),
            );
            assert!(
                matches!(err, Err(CryptoError::InvalidKey(_))),
                "bad_len={bad_len}: {:?}",
                err.err()
            );
        }
    }

    #[test]
    fn slow_drip_handshake_enforces_overall_deadline() {
        let key = generate_key();
        let (mut client, mut server) = stream_pair();
        let trickle = thread::spawn(move || {
            let _ = client.write_all(&48u16.to_be_bytes());
            for _ in 0..48 {
                if client.write_all(&[0u8]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let started = Instant::now();
        let result = Session::responder_with_deadline(
            &mut server,
            &key,
            started + Duration::from_millis(250),
        );
        let elapsed = started.elapsed();
        assert!(result.is_err());
        assert!(
            elapsed < Duration::from_secs(1),
            "slow-drip handshake should fail near 250ms deadline, took {elapsed:?}"
        );
        drop(server);
        let _ = trickle.join();
    }
}
