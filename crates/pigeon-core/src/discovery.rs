//! Local-network discovery for trusted devices (UDP broadcast probe/announce).
//!
//! Discovery is deliberately only a hint. Announcements are unauthenticated:
//! they carry a device id, the user-chosen display name and the TCP listen
//! port, and are only sent in response to a broadcast probe. A device id is
//! matched against the local trust store, and the actual connection always
//! goes through the Noise XX handshake with the pinned static key from the
//! trust store. A spoofed announcement can therefore at worst cause a failed
//! connection attempt, never an unauthenticated session.
//!
//! Wire format (v1, text datagrams on UDP port 47824 by default):
//!
//! * probe: `PASTEPIGEON_DISCOVER_V1` (sent to 255.255.255.255:47824).
//! * announce: `PASTEPIGEON_ANNOUNCE_V1 {"v":1,"protocol":"pastepigeon/1",`
//!   `"device_id":"<32 hex>","name":"<display name>","port":47823}` (unicast
//!   back to the probe's source address and port).
//!
//! Announcements never contain clipboard data, keys or pairing tokens.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::identity::sanitize_name;
use crate::protocol::PROTOCOL_VERSION;
use crate::trust::TrustStore;
use crate::Result;

/// Default UDP port used for LAN discovery probes and announcements.
pub const DEFAULT_DISCOVERY_PORT: u16 = 47824;
/// Exact datagram payload a browser broadcasts to find peers.
pub const DISCOVERY_PROBE: &[u8] = b"PASTEPIGEON_DISCOVER_V1";
/// Prefix of the JSON announcement datagram sent back to the browser.
pub const DISCOVERY_ANNOUNCE_PREFIX: &str = "PASTEPIGEON_ANNOUNCE_V1 ";
/// Upper bound accepted for announcement datagrams.
pub const MAX_ANNOUNCEMENT_BYTES: usize = 512;

const ANNOUNCE_VERSION: u8 = 1;
const RESPONDER_POLL: Duration = Duration::from_millis(250);
/// Minimum interval between replies to probes from the same source IP.
const PER_SOURCE_INTERVAL: Duration = Duration::from_millis(750);
const MAX_TRACKED_SOURCES: usize = 256;
const SOURCE_MEMORY: Duration = Duration::from_secs(30);

/// Identity metadata announced in response to a discovery probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementInfo {
    pub device_id: String,
    pub name: String,
    /// TCP port on which this device accepts PastePigeon sessions.
    pub listen_port: u16,
}

/// A validated announcement received from the local network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub device_id: String,
    pub name: String,
    /// Source IP of the announcement datagram plus the announced TCP port.
    pub addr: SocketAddr,
}

#[derive(Debug, Serialize, Deserialize)]
struct Announcement {
    v: u8,
    protocol: String,
    device_id: String,
    name: String,
    port: u16,
}

fn is_device_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Build the announcement datagram for `info`.
pub fn encode_announcement(info: &AnnouncementInfo) -> Vec<u8> {
    let announcement = Announcement {
        v: ANNOUNCE_VERSION,
        protocol: PROTOCOL_VERSION.to_string(),
        device_id: info.device_id.clone(),
        name: sanitize_name(&info.name, "PastePigeon device"),
        port: info.listen_port,
    };
    let mut out = DISCOVERY_ANNOUNCE_PREFIX.as_bytes().to_vec();
    if let Ok(json) = serde_json::to_string(&announcement) {
        out.extend_from_slice(json.as_bytes());
    }
    out
}

/// Parse and validate an announcement datagram.
///
/// Returns `None` for anything malformed, for other protocol versions, for a
/// zero TCP port, or for this device's own announcement. The datagram's source
/// IP is always used as the peer address; the payload cannot redirect the
/// connection to a third-party host.
pub fn parse_announcement(
    datagram: &[u8],
    from: SocketAddr,
    self_device_id: &str,
) -> Option<DiscoveredPeer> {
    if datagram.len() > MAX_ANNOUNCEMENT_BYTES {
        return None;
    }
    let text = std::str::from_utf8(datagram).ok()?;
    let json = text.strip_prefix(DISCOVERY_ANNOUNCE_PREFIX)?;
    let announcement: Announcement = serde_json::from_str(json).ok()?;
    if announcement.v != ANNOUNCE_VERSION || announcement.protocol != PROTOCOL_VERSION {
        return None;
    }
    let device_id = announcement.device_id.to_ascii_lowercase();
    if !is_device_id(&device_id) || device_id == self_device_id {
        return None;
    }
    if announcement.port == 0 {
        return None;
    }
    Some(DiscoveredPeer {
        device_id,
        name: sanitize_name(&announcement.name, "PastePigeon device"),
        addr: SocketAddr::new(from.ip(), announcement.port),
    })
}

/// Background responder that answers discovery probes on a UDP port.
///
/// Dropping the responder stops its thread and releases the socket.
pub struct DiscoveryResponder {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    local_addr: SocketAddr,
}

impl DiscoveryResponder {
    /// Bind `0.0.0.0:port` and announce a fixed identity.
    pub fn spawn(device_id: String, name: String, listen_port: u16, port: u16) -> Result<Self> {
        let info = AnnouncementInfo {
            device_id,
            name,
            listen_port,
        };
        Self::spawn_with(SocketAddr::from(([0, 0, 0, 0], port)), move || {
            Some(info.clone())
        })
    }

    /// Bind `bind` and ask `provider` for the current announcement on every
    /// probe. Returning `None` leaves the probe unanswered (for example while
    /// discovery is disabled in settings).
    pub fn spawn_with<F>(bind: SocketAddr, provider: F) -> Result<Self>
    where
        F: Fn() -> Option<AnnouncementInfo> + Send + 'static,
    {
        let socket = UdpSocket::bind(bind)?;
        let local_addr = socket.local_addr()?;
        socket.set_read_timeout(Some(RESPONDER_POLL))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut last_by_source: HashMap<IpAddr, Instant> = HashMap::new();
            let mut buffer = [0u8; 512];
            while !stop_thread.load(Ordering::Relaxed) {
                let (len, from) = match socket.recv_from(&mut buffer) {
                    Ok(value) => value,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock
                                | ErrorKind::TimedOut
                                | ErrorKind::Interrupted
                                | ErrorKind::ConnectionReset
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => continue,
                };
                if &buffer[..len] != DISCOVERY_PROBE {
                    continue;
                }
                let Some(info) = provider() else {
                    continue;
                };
                if info.listen_port == 0 {
                    continue;
                }
                let now = Instant::now();
                if let Some(last) = last_by_source.get(&from.ip()) {
                    if now.duration_since(*last) < PER_SOURCE_INTERVAL {
                        continue;
                    }
                }
                if !last_by_source.contains_key(&from.ip())
                    && last_by_source.len() >= MAX_TRACKED_SOURCES
                {
                    last_by_source.retain(|_, t| now.duration_since(*t) < SOURCE_MEMORY);
                    if last_by_source.len() >= MAX_TRACKED_SOURCES {
                        continue;
                    }
                }
                last_by_source.insert(from.ip(), now);
                let payload = encode_announcement(&info);
                let _ = socket.send_to(&payload, from);
            }
        });
        Ok(Self {
            stop,
            handle: Some(handle),
            local_addr,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DiscoveryResponder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Non-blocking discovery browser: broadcasts probes and collects answers.
pub struct DiscoveryBrowser {
    socket: UdpSocket,
    discovery_port: u16,
}

impl DiscoveryBrowser {
    /// Bind an ephemeral local UDP port that sends probes to
    /// `255.255.255.255:discovery_port`.
    pub fn bind(discovery_port: u16) -> Result<Self> {
        Self::bind_on(SocketAddr::from(([0, 0, 0, 0], 0)), discovery_port)
    }

    /// Same as [`DiscoveryBrowser::bind`] but with an explicit local address
    /// (used by tests on loopback).
    pub fn bind_on(local: SocketAddr, discovery_port: u16) -> Result<Self> {
        let socket = UdpSocket::bind(local)?;
        socket.set_nonblocking(true)?;
        let _ = socket.set_broadcast(true);
        Ok(Self {
            socket,
            discovery_port,
        })
    }

    pub fn discovery_port(&self) -> u16 {
        self.discovery_port
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    /// Send one probe to the limited broadcast address.
    pub fn probe(&self) -> Result<()> {
        let target = SocketAddr::from((Ipv4Addr::BROADCAST, self.discovery_port));
        self.probe_to(target)
    }

    /// Send one probe to a specific address.
    pub fn probe_to(&self, target: SocketAddr) -> Result<()> {
        self.socket.send_to(DISCOVERY_PROBE, target)?;
        Ok(())
    }

    /// Drain all pending announcements without blocking.
    pub fn drain(&self, self_device_id: &str) -> Vec<DiscoveredPeer> {
        let mut out = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((len, from)) => {
                    if let Some(peer) = parse_announcement(&buffer[..len], from, self_device_id) {
                        out.push(peer);
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        out
    }

    /// Drain pending announcements and keep only devices present in `trust`
    /// (deduplicated by device id, first answer wins).
    pub fn drain_trusted(&self, self_device_id: &str, trust: &TrustStore) -> Vec<DiscoveredPeer> {
        let mut seen = HashSet::new();
        self.drain(self_device_id)
            .into_iter()
            .filter(|peer| {
                trust.find_by_id(&peer.device_id).is_some() && seen.insert(peer.device_id.clone())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::identity::Platform;
    use crate::TrustedDevice;

    fn info(device_id: &str, name: &str, port: u16) -> AnnouncementInfo {
        AnnouncementInfo {
            device_id: device_id.to_string(),
            name: name.to_string(),
            listen_port: port,
        }
    }

    fn trust_for(device_id: &str) -> TrustStore {
        let mut trust = TrustStore::default();
        trust.devices.push(TrustedDevice {
            device_id: device_id.to_string(),
            name: "Trusted".into(),
            platform: Platform::Windows,
            static_public_key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            paired_at_ms: 0,
            permissions: Default::default(),
        });
        trust
    }

    #[test]
    fn announcement_roundtrips_and_uses_source_ip() {
        let device_id = "a".repeat(32);
        let payload = encode_announcement(&info(&device_id, "Desk PC", 47823));
        let from: SocketAddr = "192.168.1.50:55555".parse().unwrap();
        let parsed = parse_announcement(&payload, from, &"b".repeat(32)).unwrap();
        assert_eq!(parsed.device_id, device_id);
        assert_eq!(parsed.name, "Desk PC");
        assert_eq!(parsed.addr, "192.168.1.50:47823".parse().unwrap());
    }

    #[test]
    fn malformed_announcements_are_rejected() {
        let device_id = "a".repeat(32);
        let self_id = "b".repeat(32);
        let from: SocketAddr = "192.168.1.50:55555".parse().unwrap();
        let good = encode_announcement(&info(&device_id, "Desk PC", 47823));

        // Oversized datagram.
        let mut huge = good.clone();
        huge.extend(std::iter::repeat(b' ').take(MAX_ANNOUNCEMENT_BYTES));
        assert!(parse_announcement(&huge, from, &self_id).is_none());

        // Not UTF-8 / wrong prefix.
        assert!(parse_announcement(b"PASTEPIGEON_DISCOVER_V1", from, &self_id).is_none());
        assert!(parse_announcement(&[0xff, 0xfe], from, &self_id).is_none());

        // Wrong JSON after the prefix.
        assert!(parse_announcement(b"PASTEPIGEON_ANNOUNCE_V1 {not json", from, &self_id).is_none());

        // Wrong version, protocol, device id and zero port.
        for (field, value) in [
            ("v", serde_json::json!(2)),
            ("protocol", serde_json::json!("pastepigeon/2")),
            ("device_id", serde_json::json!("not-a-device-id")),
            ("port", serde_json::json!(0)),
        ] {
            let mut announcement: serde_json::Value =
                serde_json::from_slice(&good[DISCOVERY_ANNOUNCE_PREFIX.len()..]).unwrap();
            announcement[field] = value;
            let mut datagram = DISCOVERY_ANNOUNCE_PREFIX.as_bytes().to_vec();
            datagram.extend_from_slice(serde_json::to_string(&announcement).unwrap().as_bytes());
            assert!(
                parse_announcement(&datagram, from, &self_id).is_none(),
                "accepted invalid {field}"
            );
        }

        // Own announcement is ignored.
        assert!(parse_announcement(&good, from, &device_id).is_none());
    }

    #[test]
    fn responder_answers_probes_and_filters_by_trust() {
        let device_id = "c".repeat(32);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let listen_port = listener.local_addr().unwrap().port();
        let responder = DiscoveryResponder::spawn_with("127.0.0.1:0".parse().unwrap(), move || {
            Some(info(&"c".repeat(32), "Desk PC", listen_port))
        })
        .unwrap();
        let browser = DiscoveryBrowser::bind_on("127.0.0.1:0".parse().unwrap(), 0).unwrap();

        // Garbage and probes for other protocols are ignored.
        let noise = UdpSocket::bind("127.0.0.1:0").unwrap();
        noise.send_to(b"hello?", responder.local_addr()).unwrap();
        noise
            .send_to(b"PASTEPIGEON_DISCOVER_V2", responder.local_addr())
            .unwrap();

        browser.probe_to(responder.local_addr()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut found = Vec::new();
        while Instant::now() < deadline && found.is_empty() {
            found = browser.drain(&"f".repeat(32));
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(found.len(), 1, "expected one announcement");
        let peer = &found[0];
        assert_eq!(peer.device_id, device_id);
        assert_eq!(peer.name, "Desk PC");
        assert_eq!(peer.addr.port(), listen_port);
        assert_eq!(peer.addr.ip(), IpAddr::from([127, 0, 0, 1]));

        // Unknown devices are not returned by the trust-filtered drain.
        browser.probe_to(responder.local_addr()).unwrap();
        let deadline = Instant::now() + Duration::from_millis(400);
        let mut trusted = Vec::new();
        while Instant::now() < deadline && trusted.is_empty() {
            trusted = browser.drain_trusted(&"f".repeat(32), &trust_for(&"d".repeat(32)));
            thread::sleep(Duration::from_millis(20));
        }
        assert!(trusted.is_empty());

        // Trusted devices are returned.
        let expected_trust = trust_for(&device_id);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut trusted = Vec::new();
        while Instant::now() < deadline && trusted.is_empty() {
            browser.probe_to(responder.local_addr()).unwrap();
            thread::sleep(Duration::from_millis(50));
            trusted = browser.drain_trusted(&"f".repeat(32), &expected_trust);
        }
        assert_eq!(trusted.len(), 1);
        assert_eq!(trusted[0].device_id, device_id);
    }

    #[test]
    fn responder_can_decline_by_returning_none() {
        let responder =
            DiscoveryResponder::spawn_with("127.0.0.1:0".parse().unwrap(), || None).unwrap();
        let browser = DiscoveryBrowser::bind_on("127.0.0.1:0".parse().unwrap(), 0).unwrap();
        browser.probe_to(responder.local_addr()).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(browser.drain(&"f".repeat(32)).is_empty());
    }

    #[test]
    fn responder_throttles_repeated_probes_from_the_same_source() {
        let responder = DiscoveryResponder::spawn_with("127.0.0.1:0".parse().unwrap(), || {
            Some(info(&"e".repeat(32), "Burst PC", 47823))
        })
        .unwrap();
        let browser = DiscoveryBrowser::bind_on("127.0.0.1:0".parse().unwrap(), 0).unwrap();
        for _ in 0..5 {
            browser.probe_to(responder.local_addr()).unwrap();
        }
        thread::sleep(Duration::from_millis(400));
        let replies = browser.drain(&"f".repeat(32));
        assert_eq!(replies.len(), 1, "promiscuous probes should be throttled");
    }

    #[test]
    fn dropping_responder_releases_its_socket() {
        let responder = DiscoveryResponder::spawn_with("127.0.0.1:0".parse().unwrap(), || {
            Some(info(&"e".repeat(32), "Burst PC", 47823))
        })
        .unwrap();
        let addr = responder.local_addr();
        drop(responder);
        // Rebinding the exact same port succeeds once the responder stopped.
        let rebound = DiscoveryResponder::spawn_with(addr, || None).unwrap();
        assert_eq!(rebound.local_addr(), addr);
    }
}
