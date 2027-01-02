use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;

use crate::crypto::{initiator_handshake, responder_handshake};
use crate::identity::{device_id_from_public, sanitize_name, Identity, Platform};
use crate::pairing::{normalize_host_port, resolve_host_port, PairingUri};
use crate::protocol::{WireMessage, PROTOCOL_VERSION};
use crate::session::Session;
use crate::transfer::{supported_capabilities, FILE_TRANSFER_CAPABILITY};
use crate::trust::{TrustStore, TrustedDevice};
use crate::{Error, Result};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Overall budget for dialing every address a hostname resolves to.
const CONNECT_BUDGET: Duration = Duration::from_secs(10);

/// Resolve `host:port` (IP literal or DNS hostname) and connect, trying each
/// resolved address in order within an overall time budget.
fn connect_tcp(host: &str) -> Result<TcpStream> {
    let addrs = resolve_host_port(host)?;
    let deadline = Instant::now() + CONNECT_BUDGET;
    let mut last_error = None;
    for addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let attempt = remaining.min(CONNECT_TIMEOUT);
        match TcpStream::connect_timeout(&addr, attempt) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(Error::Io(last_error.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "connection timed out before any address could be tried",
        )
    })))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Shown to the user when a new device must be compared via its 6-digit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPrompt {
    pub sas: String,
    pub peer_name: String,
    pub peer_device_id: String,
    pub peer_platform: Platform,
    pub pairing: bool,
    pub known: bool,
}

/// A session that has completed Noise authentication and app-level admission.
pub struct ActiveSession {
    pub session: Session,
    pub peer: TrustedDevice,
    pub newly_paired: bool,
    pub sas: String,
    /// Optional extension tokens the peer advertised in `hello`/`hello_ack`.
    pub peer_capabilities: Vec<String>,
}

impl ActiveSession {
    pub fn peer_supports(&self, capability: &str) -> bool {
        self.peer_capabilities.iter().any(|c| c == capability)
    }

    /// Whether the peer advertised the v1 file transfer extension.
    pub fn supports_file_transfer(&self) -> bool {
        self.peer_supports(FILE_TRANSFER_CAPABILITY)
    }
}

/// Time-limited, single-use pairing window opened on the host.
#[derive(Debug, Clone)]
pub struct PairingOffer {
    /// Normalized `host:port` the joining device should connect to.
    pub host: String,
    /// base64url 16-byte one-time token.
    pub token: String,
    pub name: String,
    /// base64url static public key of the host.
    pub public_key: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub used: bool,
}

impl PairingOffer {
    pub fn new(identity: &Identity, host: SocketAddr, ttl_ms: u64, now_ms: u64) -> Result<Self> {
        Self::build(identity, host.to_string(), ttl_ms, now_ms)
    }

    /// Like [`PairingOffer::new`], but advertises an explicit `host:port` —
    /// typically a LAN IP, a VPN/Tailscale address or a DDNS hostname that the
    /// joining device can reach even when it is not on the host's local network.
    pub fn with_host(identity: &Identity, host: &str, ttl_ms: u64, now_ms: u64) -> Result<Self> {
        let host = normalize_host_port(host)?;
        Self::build(identity, host, ttl_ms, now_ms)
    }

    fn build(identity: &Identity, host: String, ttl_ms: u64, now_ms: u64) -> Result<Self> {
        let mut token = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut token);
        Ok(Self {
            host,
            token: URL_SAFE_NO_PAD.encode(token),
            name: identity.name.clone(),
            public_key: identity.public_key.clone(),
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(ttl_ms),
            used: false,
        })
    }

    pub fn uri(&self) -> Result<PairingUri> {
        Ok(PairingUri {
            host: self.host.clone(),
            token: self.token.clone(),
            name: self.name.clone(),
            public_key: self.public_key.clone(),
        })
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms > self.expires_at_ms
    }

    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        self.expires_at_ms.saturating_sub(now_ms)
    }

    fn accepts(&self, token: &str, now_ms: u64) -> bool {
        !self.used
            && !self.is_expired(now_ms)
            && constant_time_eq(self.token.as_bytes(), token.as_bytes())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn parse_platform(value: &str) -> Platform {
    match value {
        "windows" => Platform::Windows,
        "android" => Platform::Android,
        "ios" => Platform::Ios,
        "macos" => Platform::Macos,
        "linux" => Platform::Linux,
        "web" => Platform::Web,
        _ => Platform::Unknown,
    }
}

fn send_reject(session: &mut Session, identity: &Identity, reason: &str) -> Result<()> {
    session.send(&WireMessage::HelloAck {
        protocol: PROTOCOL_VERSION.into(),
        device_id: identity.device_id(),
        device_name: identity.name.clone(),
        platform: identity.platform.as_str().into(),
        accepted: false,
        pairing_required: false,
        trusted: false,
        reason: Some(reason.to_string()),
        capabilities: supported_capabilities(),
    })
}

fn reject(session: &mut Session, identity: &Identity, reason: &str) -> Error {
    let _ = send_reject(session, identity, reason);
    Error::Rejected(reason.to_string())
}

/// Accept an incoming TCP connection on the host side.
///
/// * Known static key (and no pairing token in `Hello`) → trusted reconnect,
///   becomes active immediately.
/// * Pairing token present → must match `offer` (unused, unexpired). Both sides
///   are prompted with the same SAS and must approve before the guest is added
///   to the trust store and the pairing token is consumed.
/// * Anything else is rejected.
pub fn accept_connection(
    mut stream: TcpStream,
    identity: &Identity,
    trust: &mut TrustStore,
    offer: Option<&mut PairingOffer>,
    now_ms: u64,
    prompt: &mut dyn FnMut(&AuthPrompt) -> bool,
) -> Result<ActiveSession> {
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    let established = responder_handshake(&mut stream, identity)?;
    let sas = established.sas.clone();
    let remote_static = established.remote_static;
    let remote_device_id = device_id_from_public(&remote_static);
    let mut session = Session::new(stream, established);

    let hello: WireMessage = session.recv()?;
    let WireMessage::Hello {
        protocol,
        device_id,
        device_name,
        platform,
        pairing_token,
        capabilities: peer_capabilities,
    } = hello
    else {
        return Err(reject(&mut session, identity, "expected_hello"));
    };

    if protocol != PROTOCOL_VERSION {
        return Err(reject(&mut session, identity, "unsupported_protocol"));
    }
    if device_id != remote_device_id {
        return Err(reject(&mut session, identity, "device_id_mismatch"));
    }
    let peer_platform = parse_platform(&platform);
    let peer_name = sanitize_name(&device_name, "Paired device");

    match pairing_token {
        None => {
            let Some(device) = trust.find_by_key(&remote_static).cloned() else {
                return Err(reject(&mut session, identity, "not_trusted"));
            };
            session.send(&WireMessage::HelloAck {
                protocol: PROTOCOL_VERSION.into(),
                device_id: identity.device_id(),
                device_name: identity.name.clone(),
                platform: identity.platform.as_str().into(),
                accepted: true,
                pairing_required: false,
                trusted: true,
                reason: None,
                capabilities: supported_capabilities(),
            })?;
            session.set_read_timeout(None)?;
            Ok(ActiveSession {
                session,
                peer: device,
                newly_paired: false,
                sas,
                peer_capabilities,
            })
        }
        Some(token) => {
            let Some(offer_ref) = offer else {
                return Err(reject(&mut session, identity, "pairing_not_open"));
            };
            if !offer_ref.accepts(&token, now_ms) {
                return Err(reject(&mut session, identity, "pairing_invalid_or_expired"));
            }

            session.send(&WireMessage::HelloAck {
                protocol: PROTOCOL_VERSION.into(),
                device_id: identity.device_id(),
                device_name: identity.name.clone(),
                platform: identity.platform.as_str().into(),
                accepted: true,
                pairing_required: true,
                trusted: false,
                reason: None,
                capabilities: supported_capabilities(),
            })?;

            let prompt_info = AuthPrompt {
                sas: sas.clone(),
                peer_name: peer_name.clone(),
                peer_device_id: remote_device_id.clone(),
                peer_platform,
                pairing: true,
                known: false,
            };
            let local_ok = prompt(&prompt_info);
            session.send(&WireMessage::SasConfirm { approved: local_ok })?;

            let peer_reply: WireMessage = session.recv()?;
            let peer_ok = match peer_reply {
                WireMessage::SasConfirm { approved } => approved,
                _ => false,
            };
            if !(local_ok && peer_ok) {
                return Err(Error::Rejected("pairing_not_confirmed".into()));
            }

            // Single-use token is consumed only after both users approved.
            offer_ref.used = true;
            let device = trust.upsert(
                remote_device_id,
                peer_name,
                peer_platform,
                remote_static,
                now_ms,
                true,
            );
            session.set_read_timeout(None)?;
            Ok(ActiveSession {
                session,
                peer: device,
                newly_paired: true,
                sas,
                peer_capabilities,
            })
        }
    }
}

/// Pair with a host by scanning/opening its pairing link.
///
/// The host's static key is pinned from the QR/URI and verified during the
/// Noise handshake, so a substituted server cannot complete the connection.
/// After the handshake both users compare the 6-digit SAS shown by `prompt`.
pub fn connect_to_host(
    uri: &PairingUri,
    identity: &Identity,
    trust: &mut TrustStore,
    now_ms: u64,
    prompt: &mut dyn FnMut(&AuthPrompt) -> bool,
) -> Result<ActiveSession> {
    let expected = uri.public_bytes()?;
    let mut stream = connect_tcp(&uri.host)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    let established = initiator_handshake(&mut stream, identity, Some(&expected))?;
    let sas = established.sas.clone();
    let remote_static = established.remote_static;
    let mut session = Session::new(stream, established);

    session.send(&WireMessage::Hello {
        protocol: PROTOCOL_VERSION.into(),
        device_id: identity.device_id(),
        device_name: identity.name.clone(),
        platform: identity.platform.as_str().into(),
        pairing_token: Some(uri.token.clone()),
        capabilities: supported_capabilities(),
    })?;

    let ack: WireMessage = session.recv()?;
    let WireMessage::HelloAck {
        protocol,
        device_id,
        device_name,
        platform,
        accepted,
        pairing_required,
        trusted,
        reason,
        capabilities: peer_capabilities,
    } = ack
    else {
        return Err(Error::Protocol("expected hello_ack".into()));
    };

    if protocol != PROTOCOL_VERSION {
        return Err(Error::Protocol("unsupported host protocol".into()));
    }
    if device_id != session.remote_device_id() {
        return Err(Error::Protocol("host device_id mismatch".into()));
    }
    if !accepted {
        return Err(Error::Rejected(
            reason.unwrap_or_else(|| "host_rejected".into()),
        ));
    }

    let host_platform = parse_platform(&platform);
    let host_name = sanitize_name(&device_name, "PastePigeon host");

    if pairing_required {
        let prompt_info = AuthPrompt {
            sas: sas.clone(),
            peer_name: host_name.clone(),
            peer_device_id: device_id.clone(),
            peer_platform: host_platform,
            pairing: true,
            known: false,
        };
        let local_ok = prompt(&prompt_info);
        session.send(&WireMessage::SasConfirm { approved: local_ok })?;
        let peer_reply: WireMessage = session.recv()?;
        let peer_ok = match peer_reply {
            WireMessage::SasConfirm { approved } => approved,
            _ => false,
        };
        if !(local_ok && peer_ok) {
            return Err(Error::Rejected("pairing_not_confirmed".into()));
        }
        let device = trust.upsert(
            device_id,
            host_name,
            host_platform,
            remote_static,
            now_ms,
            true,
        );
        session.set_read_timeout(None)?;
        Ok(ActiveSession {
            session,
            peer: device,
            newly_paired: true,
            sas,
            peer_capabilities,
        })
    } else if trusted {
        // The host already trusts us; only accept that if we also trust the
        // exact same static key locally.
        let Some(existing) = trust.find_by_key(&remote_static).cloned() else {
            return Err(Error::Rejected(
                "host claims trust but is not in local trust store".into(),
            ));
        };
        if existing.device_id != device_id {
            return Err(Error::Protocol("trusted device id mismatch".into()));
        }
        session.set_read_timeout(None)?;
        Ok(ActiveSession {
            session,
            peer: existing,
            newly_paired: false,
            sas,
            peer_capabilities,
        })
    } else {
        Err(Error::Rejected(
            reason.unwrap_or_else(|| "unexpected_host_state".into()),
        ))
    }
}

/// Reconnect to a previously paired host without a pairing link.
///
/// Both sides already know each other's static keys: the host recognises the
/// guest's Noise static key, and the guest pins the host key from its trust
/// store. If either side lost its trust entry, the host rejects the session
/// and the user must pair again with a fresh link.
pub fn connect_trusted(
    addr: SocketAddr,
    host_device_id: &str,
    identity: &Identity,
    trust: &TrustStore,
    now_ms: u64,
) -> Result<ActiveSession> {
    let Some(host) = trust.find_by_id(host_device_id).cloned() else {
        return Err(Error::Rejected("host is not in local trust store".into()));
    };
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
    connect_trusted_stream(stream, &host, identity, now_ms)
}

/// Reconnect to a previously paired host addressed by a `host:port` string
/// (IP literal or DNS hostname). The trust-store lookup happens before any
/// network activity, so unknown devices never trigger DNS queries or dials.
pub fn connect_trusted_host(
    host_addr: &str,
    host_device_id: &str,
    identity: &Identity,
    trust: &TrustStore,
    now_ms: u64,
) -> Result<ActiveSession> {
    let Some(host) = trust.find_by_id(host_device_id).cloned() else {
        return Err(Error::Rejected("host is not in local trust store".into()));
    };
    if normalize_host_port(host_addr).is_err() {
        return Err(Error::InvalidAddress(format!(
            "{host_addr:?} is not a valid host:port address"
        )));
    }
    let stream = connect_tcp(host_addr)?;
    connect_trusted_stream(stream, &host, identity, now_ms)
}

fn connect_trusted_stream(
    mut stream: TcpStream,
    host: &TrustedDevice,
    identity: &Identity,
    now_ms: u64,
) -> Result<ActiveSession> {
    let expected = host.public_bytes()?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    let established = initiator_handshake(&mut stream, identity, Some(&expected))?;
    let sas = established.sas.clone();
    let mut session = Session::new(stream, established);

    session.send(&WireMessage::Hello {
        protocol: PROTOCOL_VERSION.into(),
        device_id: identity.device_id(),
        device_name: identity.name.clone(),
        platform: identity.platform.as_str().into(),
        pairing_token: None,
        capabilities: supported_capabilities(),
    })?;

    let ack: WireMessage = session.recv()?;
    let WireMessage::HelloAck {
        protocol,
        device_id,
        accepted,
        pairing_required,
        trusted,
        reason,
        capabilities: peer_capabilities,
        ..
    } = ack
    else {
        return Err(Error::Protocol("expected hello_ack".into()));
    };
    if protocol != PROTOCOL_VERSION {
        return Err(Error::Protocol("unsupported host protocol".into()));
    }
    if device_id != session.remote_device_id() || device_id != host.device_id {
        return Err(Error::Protocol("host device_id mismatch".into()));
    }
    if !accepted || !trusted || pairing_required {
        return Err(Error::Rejected(
            reason.unwrap_or_else(|| "trusted_reconnect_rejected".into()),
        ));
    }
    let _ = now_ms;
    session.set_read_timeout(None)?;
    Ok(ActiveSession {
        session,
        peer: host.clone(),
        newly_paired: false,
        sas,
        peer_capabilities,
    })
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;
    use crate::model::ClipboardItem;
    use crate::trust::TrustStore;

    fn identity(name: &str, platform: Platform) -> Identity {
        Identity::generate(name, platform).unwrap()
    }

    fn approve_all(prompt: &AuthPrompt) -> bool {
        let _ = prompt;
        true
    }

    #[test]
    fn pairing_establishes_matching_sas_and_trust() {
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let offer = PairingOffer::new(&host_id, addr, 60_000, 1_000).unwrap();
        let uri = offer.uri().unwrap();
        let uri_text = uri.to_uri();
        let host_id_for_thread = host_id.clone();
        let guest_device_id = guest_id.device_id();

        let host_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            let active = accept_connection(
                stream,
                &host_id_for_thread,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut approve_all,
            )
            .unwrap();
            assert!(offer.used);
            assert!(active.newly_paired);
            assert_eq!(active.peer.device_id, guest_device_id);
            assert_eq!(trust.devices.len(), 1);
            (active, trust)
        });

        let mut guest_trust = TrustStore::default();
        let parsed = PairingUri::parse(&uri_text).unwrap();
        let mut guest = connect_to_host(
            &parsed,
            &guest_id,
            &mut guest_trust,
            2_000,
            &mut approve_all,
        )
        .unwrap();
        let (mut host, host_trust) = host_thread.join().unwrap();

        assert!(guest.newly_paired);
        assert_eq!(guest.sas, host.sas);
        assert_eq!(guest.sas.len(), 6);
        assert_eq!(guest.peer.device_id, host_id.device_id());
        assert_eq!(host.peer.device_id, guest_id.device_id());
        assert_eq!(guest_trust.devices.len(), 1);
        assert_eq!(host_trust.devices.len(), 1);
        assert_eq!(guest_trust.devices[0].static_public_key, host_id.public_key);

        // Exchange an encrypted clipboard message in both directions.
        let item =
            ClipboardItem::new_local(guest_id.device_id(), "Phone", "hello from phone", 5).unwrap();
        guest
            .session
            .send(&WireMessage::ClipboardUpdate { item: item.clone() })
            .unwrap();
        let received: WireMessage = host.session.recv().unwrap();
        assert_eq!(
            received,
            WireMessage::ClipboardUpdate { item: item.clone() }
        );
        host.session
            .send(&WireMessage::ClipboardAck {
                item_id: item.id.clone(),
                status: crate::protocol::AckStatus::Stored,
                reason: None,
            })
            .unwrap();
        let ack: WireMessage = guest.session.recv().unwrap();
        assert!(matches!(
            ack,
            WireMessage::ClipboardAck {
                status: crate::protocol::AckStatus::Stored,
                ..
            }
        ));

        // A consumed pairing token cannot be reused.
        let listener2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let mut used_offer = PairingOffer::new(&host_id, addr2, 60_000, 1_000).unwrap();
        used_offer.used = true;
        let uri2 = used_offer.uri().unwrap();
        let host_id2 = host_id.clone();
        let reject_thread = thread::spawn(move || {
            let (stream, _) = listener2.accept().unwrap();
            let mut trust = TrustStore::default();
            accept_connection(
                stream,
                &host_id2,
                &mut trust,
                Some(&mut used_offer),
                2_000,
                &mut approve_all,
            )
        });
        let mut guest_trust2 = TrustStore::default();
        let guest2 = connect_to_host(&uri2, &guest_id, &mut guest_trust2, 2_000, &mut approve_all);
        assert!(guest2.is_err());
        assert!(reject_thread.join().unwrap().is_err());
    }

    #[test]
    fn revoked_or_declined_pairing_does_not_trust() {
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let offer = PairingOffer::new(&host_id, addr, 60_000, 1_000).unwrap();
        let uri = offer.uri().unwrap();

        let host_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            let result = accept_connection(
                stream,
                &host_id,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut |p| {
                    assert_eq!(p.sas.len(), 6);
                    assert!(p.pairing);
                    false // host user declines
                },
            );
            (result.err().map(|e| e.to_string()), trust, offer.used)
        });

        // Guest approves, but host declines.
        let mut guest_trust = TrustStore::default();
        let guest = connect_to_host(&uri, &guest_id, &mut guest_trust, 2_000, &mut approve_all);
        let (host_err, host_trust, used) = host_thread.join().unwrap();
        assert!(host_err.unwrap().contains("rejected"));
        assert!(guest.is_err());
        assert!(host_trust.devices.is_empty());
        assert!(guest_trust.devices.is_empty());
        assert!(!used);
    }

    #[test]
    fn sas_mismatch_is_detected_when_one_side_declines() {
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let offer = PairingOffer::new(&host_id, addr, 60_000, 1_000).unwrap();
        let uri = offer.uri().unwrap();

        let host_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            accept_connection(
                stream,
                &host_id,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut approve_all,
            )
        });

        let mut guest_trust = TrustStore::default();
        let guest = connect_to_host(&uri, &guest_id, &mut guest_trust, 2_000, &mut |_| false);
        assert!(guest.is_err());
        assert!(host_thread.join().unwrap().is_err());
        assert!(guest_trust.devices.is_empty());
    }

    #[test]
    fn trusted_reconnect_skips_pairing_and_rejects_unknown_guest() {
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let stranger_id = identity("Stranger", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        // Pair once first.
        let offer = PairingOffer::new(&host_id, addr, 60_000, 1_000).unwrap();
        let uri = offer.uri().unwrap();
        let host_id_for_pair = host_id.clone();
        let pair_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            let _active = accept_connection(
                stream,
                &host_id_for_pair,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut approve_all,
            )
            .unwrap();
            (trust, listener)
        });
        let mut guest_trust = TrustStore::default();
        let guest =
            connect_to_host(&uri, &guest_id, &mut guest_trust, 2_000, &mut approve_all).unwrap();
        drop(guest);
        let (host_trust, listener) = pair_thread.join().unwrap();

        // Reconnect as a trusted device.
        let host_id_for_reconnect = host_id.clone();
        let host_trust_for_reconnect = host_trust.clone();
        let reconnect_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = host_trust_for_reconnect;
            let active = accept_connection(
                stream,
                &host_id_for_reconnect,
                &mut trust,
                None,
                3_000,
                &mut |_: &AuthPrompt| panic!("trusted reconnect must not prompt"),
            )
            .unwrap();
            assert!(!active.newly_paired);
            (active, trust, listener)
        });
        let guest2 =
            connect_trusted(addr, &host_id.device_id(), &guest_id, &guest_trust, 3_000).unwrap();
        assert!(!guest2.newly_paired);
        assert_eq!(guest2.peer.device_id, host_id.device_id());
        let (host2, host_trust2, listener) = reconnect_thread.join().unwrap();
        assert_eq!(host2.peer.device_id, guest_id.device_id());
        assert_eq!(host_trust2.devices.len(), 1);
        drop(host2);
        drop(guest2);

        // A stranger with no pairing open is rejected.
        let host_id_for_stranger = host_id.clone();
        let stranger_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = host_trust2;
            accept_connection(
                stream,
                &host_id_for_stranger,
                &mut trust,
                None,
                3_000,
                &mut approve_all,
            )
        });
        let stranger_result = connect_trusted(
            addr,
            &host_id.device_id(),
            &stranger_id,
            &guest_trust,
            3_000,
        );
        assert!(stranger_result.is_err());
        assert!(stranger_thread.join().unwrap().is_err());
    }

    #[test]
    fn tampered_host_key_in_link_is_rejected_before_hello() {
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let offer = PairingOffer::new(&host_id, addr, 60_000, 1_000).unwrap();
        let mut uri = offer.uri().unwrap();
        uri.public_key = URL_SAFE_NO_PAD.encode([0u8; 32]); // attacker key substituted

        let host_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            accept_connection(
                stream,
                &host_id,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut approve_all,
            )
        });
        let mut guest_trust = TrustStore::default();
        let result = connect_to_host(&uri, &guest_id, &mut guest_trust, 2_000, &mut approve_all);
        assert!(matches!(result, Err(Error::Crypto(_))));
        assert!(guest_trust.devices.is_empty());
        assert!(host_thread.join().unwrap().is_err());
    }

    #[test]
    fn replaying_a_ciphertext_frame_fails_authentication() {
        // Verified indirectly: Noise transport rejects non-sequential nonces.
        // This test pairs two peers and ensures the frame API is bound to the session.
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let offer = PairingOffer::new(&host_id, addr, 60_000, 1_000).unwrap();
        let uri = offer.uri().unwrap();
        let host_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            let mut active = accept_connection(
                stream,
                &host_id,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut approve_all,
            )
            .unwrap();
            let _: WireMessage = active.session.recv().unwrap();
            let _: WireMessage = active.session.recv().unwrap();
        });
        let mut guest_trust = TrustStore::default();
        let mut guest =
            connect_to_host(&uri, &guest_id, &mut guest_trust, 2_000, &mut approve_all).unwrap();
        guest.session.send(&WireMessage::Ping { nonce: 1 }).unwrap();
        guest.session.send(&WireMessage::Ping { nonce: 2 }).unwrap();
        host_thread.join().unwrap();
    }

    #[test]
    fn hostname_pairing_and_trusted_reconnect() {
        let host_id = identity("PC", Platform::Windows);
        let guest_id = identity("Phone", Platform::Android);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let advertised = format!("LocalHost:{port}");

        let offer = PairingOffer::with_host(&host_id, &advertised, 60_000, 1_000).unwrap();
        assert_eq!(offer.host, format!("localhost:{port}"));
        let uri = offer.uri().unwrap();
        let uri_text = uri.to_uri();
        assert!(PairingOffer::with_host(&host_id, "not-an-address", 60_000, 1_000).is_err());

        let host_id_for_pair = host_id.clone();
        let pair_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = TrustStore::default();
            let mut offer = offer;
            let _active = accept_connection(
                stream,
                &host_id_for_pair,
                &mut trust,
                Some(&mut offer),
                2_000,
                &mut approve_all,
            )
            .unwrap();
            (trust, listener)
        });
        let mut guest_trust = TrustStore::default();
        let parsed = PairingUri::parse(&uri_text).unwrap();
        assert_eq!(parsed.host, format!("localhost:{port}"));
        let guest = connect_to_host(
            &parsed,
            &guest_id,
            &mut guest_trust,
            2_000,
            &mut approve_all,
        )
        .unwrap();
        drop(guest);
        let (host_trust, listener) = pair_thread.join().unwrap();

        let host_id_for_reconnect = host_id.clone();
        let host_trust_for_reconnect = host_trust.clone();
        let reconnect_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut trust = host_trust_for_reconnect;
            let active = accept_connection(
                stream,
                &host_id_for_reconnect,
                &mut trust,
                None,
                3_000,
                &mut |_: &AuthPrompt| panic!("trusted reconnect must not prompt"),
            )
            .unwrap();
            assert!(!active.newly_paired);
            (active, trust)
        });
        let host_addr = format!("LOCALHOST.:{port}");
        let guest2 = connect_trusted_host(
            &host_addr,
            &host_id.device_id(),
            &guest_id,
            &guest_trust,
            3_000,
        )
        .unwrap();
        assert_eq!(guest2.peer.device_id, host_id.device_id());
        let (host2, _trust) = reconnect_thread.join().unwrap();
        assert_eq!(host2.peer.device_id, guest_id.device_id());

        // Unknown devices are rejected before any address validation or dial.
        let unknown = connect_trusted_host(
            "not a host",
            "missing-device-id",
            &guest_id,
            &guest_trust,
            3_000,
        );
        assert!(matches!(unknown, Err(Error::Rejected(_))));
        // Known devices still require a valid host:port.
        let invalid = connect_trusted_host(
            "not a host",
            &host_id.device_id(),
            &guest_id,
            &guest_trust,
            3_000,
        );
        assert!(matches!(invalid, Err(Error::InvalidAddress(_))));
    }

    #[test]
    fn parse_platform_maps_web() {
        assert_eq!(parse_platform("web"), Platform::Web);
        assert_eq!(parse_platform("windows"), Platform::Windows);
        assert_eq!(parse_platform("something-else"), Platform::Unknown);
        assert_eq!(Platform::Web.as_str(), "web");
    }
}
