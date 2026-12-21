//! Authenticated LAN UDP discovery for locating a Sean Toolbox Link Hub.
//!
//! Beacons carry HMAC-SHA256 authenticated metadata using the shared `link.key`
//! so unauthenticated LAN hosts cannot inject fake hub entries. Actual TCP
//! connections still require a full Noise NNpsk0 handshake.

use crate::crypto::KEY_BYTES;
use crate::identity::validate_device_id;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashMap,
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_DISCOVERY_PORT: u16 = 24804;
pub const DISCOVERY_PROTO_VERSION: u16 = 1;
const MAGIC: &[u8; 4] = b"STLB";
const DOMAIN_SEP: &[u8] = b"sean-toolbox-link-beacon-v1";
const TAG_LEN: usize = 32;
const MAX_BEACON_BYTES: usize = 1024;
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(3);
const HUB_TTL: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubBeacon {
    pub proto_ver: u16,
    pub device_id: String,
    pub device_name: String,
    pub clipboard_port: u16,
    pub kvm_port: u16,
    pub nonce: [u8; 16],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredHub {
    pub device_id: String,
    pub device_name: String,
    pub ip: IpAddr,
    pub clipboard_port: u16,
    pub kvm_port: u16,
    pub last_seen: Instant,
}

impl DiscoveredHub {
    pub fn clipboard_addr(&self) -> SocketAddr {
        SocketAddr::new(self.ip, self.clipboard_port)
    }

    pub fn kvm_addr(&self) -> SocketAddr {
        SocketAddr::new(self.ip, self.kvm_port)
    }
}

pub fn encode_beacon(beacon: &HubBeacon, key: &[u8; KEY_BYTES]) -> Result<Vec<u8>, String> {
    validate_device_id(&beacon.device_id)?;
    let payload = serde_json::to_vec(beacon).map_err(|e| e.to_string())?;
    let total = MAGIC.len() + TAG_LEN + payload.len();
    if total > MAX_BEACON_BYTES {
        return Err("discovery beacon exceeds maximum packet size".into());
    }
    let mut mac =
        HmacSha256::new_from_slice(key).map_err(|_| "invalid HMAC key length".to_owned())?;
    mac.update(DOMAIN_SEP);
    mac.update(&payload);
    let tag = mac.finalize().into_bytes();

    let mut packet = Vec::with_capacity(total);
    packet.extend_from_slice(MAGIC);
    packet.extend_from_slice(&tag);
    packet.extend_from_slice(&payload);
    Ok(packet)
}

pub fn decode_beacon(packet: &[u8], key: &[u8; KEY_BYTES]) -> Result<HubBeacon, String> {
    if packet.len() < MAGIC.len() + TAG_LEN + 2 || packet.len() > MAX_BEACON_BYTES {
        return Err("invalid beacon size".into());
    }
    if &packet[..MAGIC.len()] != MAGIC {
        return Err("invalid beacon magic".into());
    }
    let tag = &packet[MAGIC.len()..MAGIC.len() + TAG_LEN];
    let payload = &packet[MAGIC.len() + TAG_LEN..];

    let mut mac =
        HmacSha256::new_from_slice(key).map_err(|_| "invalid HMAC key length".to_owned())?;
    mac.update(DOMAIN_SEP);
    mac.update(payload);
    mac.verify_slice(tag)
        .map_err(|_| "beacon HMAC authentication failed".to_owned())?;

    let beacon: HubBeacon = serde_json::from_slice(payload).map_err(|e| e.to_string())?;
    if beacon.proto_ver != DISCOVERY_PROTO_VERSION {
        return Err(format!(
            "unsupported discovery version {}",
            beacon.proto_ver
        ));
    }
    validate_device_id(&beacon.device_id)?;
    Ok(beacon)
}

/// Periodically broadcasts authenticated Hub beacons on the LAN.
pub struct DiscoveryAnnouncer {
    stop: Arc<AtomicBool>,
    signal: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<thread::JoinHandle<()>>,
}

impl DiscoveryAnnouncer {
    pub fn start(
        port: u16,
        device_id: String,
        device_name: String,
        clipboard_port: u16,
        kvm_port: u16,
        key: [u8; KEY_BYTES],
    ) -> Result<Self, String> {
        validate_device_id(&device_id)?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .map_err(|e| format!("bind discovery sender: {e}"))?;
        socket
            .set_broadcast(true)
            .map_err(|e| format!("enable broadcast: {e}"))?;
        let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        let (t_stop, t_signal) = (stop.clone(), signal.clone());
        let thread = thread::Builder::new()
            .name("link-discovery-announce".into())
            .spawn(move || {
                while !t_stop.load(Ordering::Acquire) {
                    let mut nonce = [0u8; 16];
                    rand::rng().fill_bytes(&mut nonce);
                    let beacon = HubBeacon {
                        proto_ver: DISCOVERY_PROTO_VERSION,
                        device_id: device_id.clone(),
                        device_name: device_name.clone(),
                        clipboard_port,
                        kvm_port,
                        nonce,
                    };
                    if let Ok(packet) = encode_beacon(&beacon, &key) {
                        let _ = socket.send_to(&packet, target);
                    }
                    let (lock, cvar) = &*t_signal;
                    let guard = lock.lock().unwrap();
                    if *guard {
                        break;
                    }
                    let _ = cvar.wait_timeout(guard, ANNOUNCE_INTERVAL);
                }
            })
            .map_err(|e| format!("spawn discovery announcer: {e}"))?;
        Ok(Self {
            stop,
            signal,
            thread: Some(thread),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let (lock, cvar) = &*self.signal;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for DiscoveryAnnouncer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Listens for authenticated Hub beacons on the LAN and tracks active Hubs.
pub struct DiscoveryScanner {
    hubs: Arc<Mutex<HashMap<String, DiscoveredHub>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl DiscoveryScanner {
    pub fn start(port: u16, key: [u8; KEY_BYTES]) -> Result<Self, String> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))
            .map_err(|e| format!("bind discovery listener on {port}: {e}"))?;
        socket
            .set_read_timeout(Some(Duration::from_millis(250)))
            .map_err(|e| format!("set discovery timeout: {e}"))?;
        let hubs = Arc::new(Mutex::new(HashMap::<String, DiscoveredHub>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (t_hubs, t_stop) = (hubs.clone(), stop.clone());
        let thread = thread::Builder::new()
            .name("link-discovery-scan".into())
            .spawn(move || {
                let mut buf = [0u8; MAX_BEACON_BYTES];
                while !t_stop.load(Ordering::Acquire) {
                    match socket.recv_from(&mut buf) {
                        Ok((len, src)) => {
                            if let Ok(beacon) = decode_beacon(&buf[..len], &key) {
                                let now = Instant::now();
                                let mut map = t_hubs.lock().unwrap();
                                map.retain(|_, h| now.duration_since(h.last_seen) <= HUB_TTL);
                                map.insert(
                                    beacon.device_id.clone(),
                                    DiscoveredHub {
                                        device_id: beacon.device_id,
                                        device_name: beacon.device_name,
                                        ip: src.ip(),
                                        clipboard_port: beacon.clipboard_port,
                                        kvm_port: beacon.kvm_port,
                                        last_seen: now,
                                    },
                                );
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::WouldBlock
                                    | ErrorKind::TimedOut
                                    | ErrorKind::Interrupted
                            ) =>
                        {
                            let now = Instant::now();
                            let mut map = t_hubs.lock().unwrap();
                            map.retain(|_, h| now.duration_since(h.last_seen) <= HUB_TTL);
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(200));
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn discovery scanner: {e}"))?;
        Ok(Self {
            hubs,
            stop,
            thread: Some(thread),
        })
    }

    pub fn discovered(&self) -> Vec<DiscoveredHub> {
        let now = Instant::now();
        let mut map = self.hubs.lock().unwrap();
        map.retain(|_, h| now.duration_since(h.last_seen) <= HUB_TTL);
        let mut list: Vec<_> = map.values().cloned().collect();
        list.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        list
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for DiscoveryScanner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::generate_key;

    #[test]
    fn beacon_round_trip_and_tamper_rejection() {
        let key = generate_key();
        let wrong_key = generate_key();
        let beacon = HubBeacon {
            proto_ver: DISCOVERY_PROTO_VERSION,
            device_id: "u26".into(),
            device_name: "sean-ubuntu".into(),
            clipboard_port: 24802,
            kvm_port: 24803,
            nonce: [7u8; 16],
        };
        let mut packet = encode_beacon(&beacon, &key).unwrap();
        assert_eq!(decode_beacon(&packet, &key).unwrap(), beacon);
        assert!(decode_beacon(&packet, &wrong_key).is_err());

        // Tamper with payload byte -> MAC verification fails.
        let last = packet.len() - 1;
        packet[last] ^= 0x01;
        assert!(decode_beacon(&packet, &key).is_err());
    }

    #[test]
    fn loopback_beacon_is_received_by_scanner() {
        let key = generate_key();
        let probe = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let scanner = DiscoveryScanner::start(port, key).unwrap();
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let beacon = HubBeacon {
            proto_ver: DISCOVERY_PROTO_VERSION,
            device_id: "hub-1".into(),
            device_name: "Desk Hub".into(),
            clipboard_port: 24802,
            kvm_port: 24803,
            nonce: [3u8; 16],
        };
        let pkt = encode_beacon(&beacon, &key).unwrap();
        sender.send_to(&pkt, (Ipv4Addr::LOCALHOST, port)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut found = Vec::new();
        while Instant::now() < deadline {
            found = scanner.discovered();
            if !found.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].device_id, "hub-1");
        assert_eq!(found[0].kvm_port, 24803);
    }
}
