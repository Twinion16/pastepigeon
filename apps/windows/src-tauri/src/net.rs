//! Networking: listener, incoming admission, trusted connects and the
//! per-session event loop. All messages are end-to-end encrypted by
//! `pigeon-core` (Noise XX / ChaCha20-Poly1305).

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use pigeon_core::discovery::{AnnouncementInfo, DiscoveryBrowser, DiscoveryResponder};
use pigeon_core::protocol::{AckStatus, WireMessage};
use pigeon_core::transfer::{FileOffer, FileReceiver, OutgoingFile};
use pigeon_core::{accept_connection, connect_trusted_host, now_ms};
use pigeon_core::{ActiveSession, AuthPrompt, CaptureOutcome, RemoteOutcome, Session, TrustStore};
use tauri::{AppHandle, Emitter, Manager};

use crate::dto::{NetworkCandidateDto, PairingRequestEvent, ToastEvent, TransferProgressEvent};
use crate::rate_limit::RateLimiter;
use crate::state::{AppState, LockExt, SessionCmd, SessionHandle};

/// Maximum simultaneous inbound handshakes; excess connections are dropped.
const MAX_ADMISSIONS: u64 = 16;
/// Per-source-IP limit for new inbound TCP connections on the device port.
const INBOUND_RATE_LIMIT: u32 = 30;
const INBOUND_RATE_WINDOW: Duration = Duration::from_secs(10);
/// How long the SAS prompt stays open on this PC before auto-declining.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a session thread polls its socket for incoming frames.
const SESSION_POLL: Duration = Duration::from_millis(25);
/// How often the reconnect loop looks for offline trusted devices to redial.
const RECONNECT_TICK: Duration = Duration::from_secs(5);
/// Minimum time between reconnect attempts to the same device.
const RECONNECT_RETRY_MS: u64 = 20_000;
/// How long the reconnect loop waits for LAN discovery answers per round.
const DISCOVERY_WAIT_MS: u64 = 650;
/// File chunks streamed per session-loop iteration while a transfer is active.
/// Yielding between batches keeps the loop reading peer messages instead of
/// blocking on one long burst (so an opposite-direction transfer, acks and
/// pings keep flowing while a file is being sent).
const CHUNKS_PER_TICK: usize = 16;

struct ResetFlag<'a>(&'a AtomicBool);

impl Drop for ResetFlag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct CountGuard<'a>(&'a std::sync::atomic::AtomicU64);

impl Drop for CountGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LanInterface {
    name: String,
    ip: Ipv4Addr,
}

fn usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && !ip.is_multicast()
        && !ip.is_documentation()
}

/// Lower is better. Virtual adapters (Hyper-V, WSL, Docker, VPN tunnels) are
/// ranked last because phones on the Wi-Fi cannot reach them even though they
/// often win the default-route lookup on developer machines.
fn interface_penalty(name: &str) -> u8 {
    let normalized = name.trim().to_ascii_lowercase();
    const VIRTUAL: &[&str] = &[
        "vethernet",
        "hyper-v",
        "wsl",
        "virtualbox",
        "vmware",
        "docker",
        "tailscale",
        "zerotier",
        "wireguard",
        "openvpn",
        "tap-",
        "tun",
        "vpn",
        "loopback",
        "bluetooth",
        "npcap",
        "hamachi",
        "radmin",
        "teredo",
        "isatap",
    ];
    if VIRTUAL.iter().any(|marker| normalized.contains(marker)) {
        return 50;
    }
    const WIRELESS: &[&str] = &["wi-fi", "wifi", "wlan", "wireless", "无线"];
    if WIRELESS.iter().any(|marker| normalized.contains(marker)) || normalized.starts_with("wl") {
        return 0;
    }
    const WIRED: &[&str] = &["ethernet", "本地连接", "以太网"];
    if WIRED.iter().any(|marker| normalized.contains(marker))
        || normalized.starts_with("eth")
        || normalized.starts_with("en")
    {
        return 5;
    }
    10
}

fn ip_class_penalty(ip: Ipv4Addr) -> u8 {
    let octets = ip.octets();
    if ip.is_private() {
        0
    } else if octets[0] == 100 && (octets[1] & 0xc0) == 64 {
        // Carrier-grade NAT (100.64.0.0/10) is commonly a VPN overlay such as
        // Tailscale, so keep it behind ordinary LAN ranges.
        2
    } else {
        1
    }
}

/// Rank usable IPv4 LAN candidates: real wireless/wired private addresses
/// first, virtual adapters and VPN overlays last. `route_ip` (the address the
/// default route would use) only breaks ties.
type ScoredLanIp = ((u8, u8, u8, [u8; 4]), Ipv4Addr);

fn rank_lan_ips(interfaces: &[LanInterface], route_ip: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut scored: Vec<ScoredLanIp> = Vec::new();
    for iface in interfaces {
        if !usable_lan_ipv4(iface.ip) {
            continue;
        }
        let score = (
            interface_penalty(&iface.name),
            ip_class_penalty(iface.ip),
            u8::from(route_ip != Some(iface.ip)),
            iface.ip.octets(),
        );
        scored.push((score, iface.ip));
    }
    scored.sort_by_key(|(score, _)| *score);
    let mut result: Vec<Ipv4Addr> = Vec::new();
    for (_, ip) in scored {
        if !result.contains(&ip) {
            result.push(ip);
        }
    }
    result
}

fn route_local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // Connecting a UDP socket sends no packets; it only asks the OS which
    // local address the default route would use.
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if usable_lan_ipv4(ip) => Some(ip),
        _ => None,
    }
}

/// All LAN addresses to advertise, best candidate first. Falls back to
/// loopback only when no usable network interface exists.
pub fn lan_addrs(port: u16) -> Vec<SocketAddr> {
    let mut interfaces = Vec::new();
    if let Ok(list) = if_addrs::get_if_addrs() {
        for iface in list {
            if !iface.is_oper_up() || iface.is_p2p {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                interfaces.push(LanInterface {
                    name: iface.name,
                    ip: v4.ip,
                });
            }
        }
    }
    let route_ip = route_local_ipv4();
    let mut ips = rank_lan_ips(&interfaces, route_ip);
    if ips.is_empty() {
        if let Some(ip) = route_ip {
            ips.push(ip);
        }
    }
    if ips.is_empty() {
        ips.push(Ipv4Addr::LOCALHOST);
    }
    ips.into_iter()
        .map(|ip| SocketAddr::new(IpAddr::V4(ip), port))
        .collect()
}

/// Best LAN address to advertise in QR codes: the top-ranked interface, or
/// loopback when offline.
pub fn advertised_addr(port: u16) -> SocketAddr {
    lan_addrs(port)
        .into_iter()
        .next()
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))
}

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (octets[1] & 0xc0) == 64
}

/// Coarse interface kind for the far-from-home candidate picker.
///
/// VPN/overlay adapters (Tailscale, WireGuard, ZeroTier, OpenVPN, …) and
/// carrier-grade-NAT addresses (100.64.0.0/10, the range Tailscale uses) are
/// detected first because they give the other device a route from outside the
/// local Wi-Fi.
fn classify_interface(name: &str, ip: Ipv4Addr) -> &'static str {
    let normalized = name.trim().to_ascii_lowercase();
    const VPN: &[&str] = &[
        "tailscale",
        "zerotier",
        "wireguard",
        "openvpn",
        "wintun",
        "tap-",
        "tun",
        "vpn",
        "hamachi",
        "radmin",
        "teredo",
        "isatap",
        "nordlynx",
        "mullvad",
        "proton",
        "anyconnect",
        "globalprotect",
        "fortinet",
        "fortissl",
        "softether",
        "ppp",
    ];
    if VPN.iter().any(|marker| normalized.contains(marker))
        || normalized.starts_with("wg")
        || is_cgnat(ip)
    {
        return "vpn";
    }
    const VIRTUAL: &[&str] = &[
        "vethernet",
        "hyper-v",
        "wsl",
        "virtualbox",
        "vmware",
        "docker",
        "loopback",
        "bluetooth",
        "npcap",
        "virtual",
        "pseudo",
    ];
    if VIRTUAL.iter().any(|marker| normalized.contains(marker)) {
        return "virtual";
    }
    const WIRELESS: &[&str] = &["wi-fi", "wifi", "wlan", "wireless", "无线"];
    if WIRELESS.iter().any(|marker| normalized.contains(marker)) || normalized.starts_with("wl") {
        return "wifi";
    }
    const WIRED: &[&str] = &["ethernet", "本地连接", "以太网"];
    if WIRED.iter().any(|marker| normalized.contains(marker))
        || normalized.starts_with("eth")
        || normalized.starts_with("en")
    {
        return "wired";
    }
    "other"
}

fn candidate_kind_rank(kind: &str) -> u8 {
    match kind {
        "vpn" => 0,
        "wifi" => 1,
        "wired" => 2,
        "other" => 3,
        "virtual" => 4,
        _ => 5,
    }
}

struct RankedCandidate<'a> {
    kind: &'static str,
    name: &'a str,
    ip: Ipv4Addr,
    score: (u8, u8, u8, [u8; 4], String),
}

/// Build the far-from-home candidate list from raw interfaces. Unlike
/// `rank_lan_ips`, VPN/overlay adapters come first because the joining device
/// is not assumed to be on the same Wi-Fi.
fn build_network_candidates(
    interfaces: &[LanInterface],
    route_ip: Option<Ipv4Addr>,
    listen_port: u16,
    web_port: Option<u16>,
) -> Vec<NetworkCandidateDto> {
    let mut ranked: Vec<RankedCandidate> = interfaces
        .iter()
        .filter(|iface| usable_lan_ipv4(iface.ip))
        .map(|iface| {
            let kind = classify_interface(&iface.name, iface.ip);
            let score = (
                candidate_kind_rank(kind),
                ip_class_penalty(iface.ip),
                u8::from(route_ip != Some(iface.ip)),
                iface.ip.octets(),
                iface.name.trim().to_ascii_lowercase(),
            );
            RankedCandidate {
                kind,
                name: iface.name.as_str(),
                ip: iface.ip,
                score,
            }
        })
        .collect();
    ranked.sort_by(|a, b| a.score.cmp(&b.score));

    let mut out: Vec<NetworkCandidateDto> = Vec::new();
    let mut seen: HashSet<Ipv4Addr> = HashSet::new();
    for candidate in ranked {
        if !seen.insert(candidate.ip) {
            continue;
        }
        out.push(NetworkCandidateDto {
            name: candidate.name.to_string(),
            kind: candidate.kind.to_string(),
            ip: candidate.ip.to_string(),
            pair_addr: format!("{}:{listen_port}", candidate.ip),
            web_url: web_port.map(|port| format!("http://{}:{port}", candidate.ip)),
            recommended: candidate.kind == "vpn",
        });
    }
    if out.is_empty() {
        let loopback = Ipv4Addr::LOCALHOST;
        out.push(NetworkCandidateDto {
            name: "Loopback".to_string(),
            kind: "loopback".to_string(),
            ip: loopback.to_string(),
            pair_addr: format!("{loopback}:{listen_port}"),
            web_url: web_port.map(|port| format!("http://{loopback}:{port}")),
            recommended: false,
        });
    }
    out
}

/// Every address the user can advertise when pairing across networks: VPN /
/// overlay adapters first, then Wi-Fi, wired, other and virtual adapters, with
/// loopback only as a last resort. `web_port` is `Some(port)` only while the
/// phone web server is actually running.
pub fn network_candidates(listen_port: u16, web_port: Option<u16>) -> Vec<NetworkCandidateDto> {
    let mut interfaces = Vec::new();
    if let Ok(list) = if_addrs::get_if_addrs() {
        for iface in list {
            if !iface.is_oper_up() || iface.is_p2p {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                interfaces.push(LanInterface {
                    name: iface.name,
                    ip: v4.ip,
                });
            }
        }
    }
    build_network_candidates(&interfaces, route_local_ipv4(), listen_port, web_port)
}

/// Import clipboard text that was already present when the app launched into
/// local history without broadcasting it to peers. While sync is paused only
/// the clipboard state is primed, matching the normal paused behaviour.
pub fn import_startup_clipboard(app: &AppHandle, text: &str) {
    if text.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    if state.settings.lock_ok().sync_paused {
        state.engine.lock_ok().prime_clipboard(Some(text));
        return;
    }
    let outcome = state.engine.lock_ok().capture_local(text, now_ms());
    if matches!(outcome, CaptureOutcome::Stored { .. }) {
        if let Err(error) = state.save_history() {
            eprintln!("pastepigeon: {error}");
        }
        let _ = app.emit("refresh", ());
    }
}

/// Accept connections forever on the bound listener.
pub fn spawn_listener(app: AppHandle, listener: TcpListener) {
    thread::spawn(move || {
        let limiter = RateLimiter::new(INBOUND_RATE_LIMIT, INBOUND_RATE_WINDOW);
        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let Some(peer) = stream.peer_addr().ok() else {
                        drop(stream);
                        continue;
                    };
                    if !limiter.allow(peer.ip()) {
                        drop(stream);
                        continue;
                    }
                    let active = app
                        .state::<AppState>()
                        .active_admissions
                        .load(Ordering::SeqCst);
                    if active >= MAX_ADMISSIONS {
                        drop(stream);
                        continue;
                    }
                    let app = app.clone();
                    thread::spawn(move || handle_incoming(app, stream));
                }
                Err(error) => {
                    eprintln!("pastepigeon: accept failed: {error}");
                    thread::sleep(Duration::from_millis(100));
                }
            }
        }
    });
}

/// Run Noise + admission for one inbound TCP connection.
///
/// The blocking admission (which may include waiting up to two minutes for the
/// user to compare the code) runs on this connection's own thread against
/// snapshots of the identity, trust store and pairing offer so the UI never
/// blocks. Newly paired devices are merged back into the real trust store
/// only after the handshake succeeded and the pairing offer is still current.
pub(crate) fn handle_incoming(app: AppHandle, stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let state = app.state::<AppState>();
    let active = state.active_admissions.fetch_add(1, Ordering::SeqCst);
    let _count_guard = CountGuard(&state.active_admissions);
    if active >= MAX_ADMISSIONS {
        return;
    }

    let identity = state.identity.lock_ok().clone();
    let mut trust_snapshot = state.trust.lock_ok().clone();
    let now = now_ms();
    let mut offer_snapshot = state
        .pairing
        .lock_ok()
        .as_ref()
        .map(|active| active.offer.clone())
        .filter(|offer| !offer.used && !offer.is_expired(now));

    // Pairing admissions are serialized so two simultaneous scanners cannot
    // both trigger SAS prompts against the same one-time offer.
    let _pairing_guard = if offer_snapshot.is_some() {
        match state
            .pairing_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => Some(ResetFlag(&state.pairing_busy)),
            Err(_) => return,
        }
    } else {
        None
    };

    let pairing_token: Option<String> = offer_snapshot.as_ref().map(|offer| offer.token.clone());
    let result = {
        let mut prompt = |prompt: &AuthPrompt| request_pairing_approval(&app, prompt);
        accept_connection(
            stream,
            &identity,
            &mut trust_snapshot,
            offer_snapshot.as_mut(),
            now,
            &mut prompt,
        )
    };

    let active = match result {
        Ok(active) => active,
        Err(_error) => {
            // Handshake failures (strangers, expired tokens, declined codes)
            // are expected on an open port; never surface them as toasts.
            return;
        }
    };

    if active.newly_paired {
        let now = now_ms();
        // The offer consumed by accept_connection must still be the live offer.
        let offer_ok = match (&pairing_token, offer_snapshot.as_ref()) {
            (Some(token), Some(snapshot)) if snapshot.used => {
                let mut guard = state.pairing.lock_ok();
                match guard.as_mut() {
                    Some(current)
                        if current.offer.token == *token
                            && !current.offer.used
                            && !current.offer.is_expired(now) =>
                    {
                        current.offer.used = true;
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if !offer_ok {
            let mut session = active.session;
            let _ = session.send(&WireMessage::Goodbye {
                reason: Some("pairing window closed".into()),
            });
            session.shutdown();
            return;
        }

        // Merge only the newly paired device into the authoritative trust
        // store, then persist it before the session starts exchanging data.
        if let Ok(public_key) = active.peer.public_bytes() {
            let mut trust = state.trust.lock_ok();
            trust.upsert(
                active.peer.device_id.clone(),
                active.peer.name.clone(),
                active.peer.platform,
                public_key,
                now,
                true,
            );
            let snapshot = trust.clone();
            drop(trust);
            if let Err(error) = snapshot.save(&state.paths.trust) {
                eprintln!("pastepigeon: saving trust store failed: {error}");
            }
        }
        *state.pairing.lock_ok() = None;
        emit_toast(
            &app,
            "success",
            &format!("Paired with {}.", active.peer.name),
        );
    }

    spawn_session(&app, active);
}

/// Ask the user on this PC to confirm the 6-digit code shown on both screens.
/// Blocks the calling admission thread until the user answers, the prompt
/// times out, or the pairing window is closed.
fn request_pairing_approval(app: &AppHandle, prompt: &AuthPrompt) -> bool {
    let state = app.state::<AppState>();
    let id = state.next_prompt_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<bool>();
    state.pending_pairing.lock_ok().insert(id, tx);

    crate::show_main_window(app);
    let _ = app.emit(
        "pairing-request",
        PairingRequestEvent {
            id,
            sas: prompt.sas.clone(),
            peer_name: prompt.peer_name.clone(),
            peer_platform: prompt.peer_platform.as_str().to_string(),
            peer_device_id: prompt.peer_device_id.clone(),
        },
    );

    // A timeout or dropped sender counts as a decline.
    let approved = rx.recv_timeout(PROMPT_TIMEOUT).unwrap_or_default();
    state.pending_pairing.lock_ok().remove(&id);
    let _ = app.emit("pairing-request-resolved", id);
    approved
}

/// Register a freshly admitted session and start its event-loop thread.
pub fn spawn_session(app: &AppHandle, active: ActiveSession) {
    let state = app.state::<AppState>();
    let session_id = state.next_session_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<SessionCmd>();
    let supports_files = active.supports_file_transfer();
    let sending = Arc::new(AtomicBool::new(false));
    let handle = SessionHandle {
        session_id,
        peer_id: active.peer.device_id.clone(),
        name: active.peer.name.clone(),
        platform: active.peer.platform,
        connected_at_ms: now_ms(),
        supports_files,
        sending_file: sending.clone(),
        tx,
    };
    {
        let mut registry = state.sessions.lock_ok();
        if let Some(previous) = registry.sessions.insert(handle.peer_id.clone(), handle) {
            let _ = previous.tx.send(SessionCmd::Close);
        }
    }
    let _ = app.emit("refresh", ());

    let app = app.clone();
    thread::spawn(move || session_loop(app, active, rx, session_id, sending));
}

/// One outgoing file transfer per session, with its handshake phase.
struct OutgoingTransfer {
    file: OutgoingFile,
    phase: SendPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendPhase {
    /// Offer sent, waiting for `file_response`.
    AwaitingAccept,
    /// Accepted; stream chunks across loop iterations.
    Streaming,
    /// `file_complete` sent, waiting for the receiver's `file_result`.
    AwaitingResult,
}

/// Emit a progress snapshot for an outgoing or incoming file transfer.
#[allow(clippy::too_many_arguments)]
fn emit_transfer(
    app: &AppHandle,
    peer_id: &str,
    peer_name: &str,
    direction: &'static str,
    transfer_id: &str,
    file_name: &str,
    bytes_done: u64,
    bytes_total: u64,
    phase: &'static str,
) {
    let _ = app.emit(
        "transfer-progress",
        TransferProgressEvent {
            peer_id: peer_id.to_string(),
            peer_name: peer_name.to_string(),
            direction,
            transfer_id: transfer_id.to_string(),
            file_name: display_name(file_name, 96),
            bytes_done,
            bytes_total,
            phase,
        },
    );
}

fn session_loop(
    app: AppHandle,
    active: ActiveSession,
    rx: Receiver<SessionCmd>,
    session_id: u64,
    sending: Arc<AtomicBool>,
) {
    let state = app.state::<AppState>();
    let peer_id = active.peer.device_id.clone();
    let peer_name = active.peer.name.clone();
    let supports_files = active.supports_file_transfer();
    let mut session = active.session;
    let _ = session.set_nonblocking(true);
    // One incoming transfer at a time, written into `<data-dir>/received`.
    let mut receiver = FileReceiver::new(state.paths.received_dir());
    // At most one outgoing file per session while its offer is pending.
    let mut outgoing: Option<OutgoingTransfer> = None;
    // Throttle clock for incoming `transfer-progress` events.
    let mut last_progress = Instant::now();

    'outer: loop {
        loop {
            match rx.try_recv() {
                Ok(SessionCmd::Send(message)) => {
                    if session.send(&message).is_err() {
                        break 'outer;
                    }
                }
                Ok(SessionCmd::SendFile(file)) => {
                    if outgoing.is_some() {
                        sending.store(false, Ordering::SeqCst);
                        emit_toast(
                            &app,
                            "warning",
                            &format!("A file is already being sent to {peer_name}."),
                        );
                        continue;
                    }
                    let offer = file.offer().clone();
                    match session.send(&file.offer_message()) {
                        Ok(()) => {
                            emit_transfer(
                                &app,
                                &peer_id,
                                &peer_name,
                                "send",
                                &offer.transfer_id,
                                &offer.name,
                                0,
                                offer.size,
                                "offering",
                            );
                            outgoing = Some(OutgoingTransfer {
                                file,
                                phase: SendPhase::AwaitingAccept,
                            });
                            let _ = app.emit("refresh", ());
                        }
                        Err(_) => {
                            emit_transfer(
                                &app,
                                &peer_id,
                                &peer_name,
                                "send",
                                &offer.transfer_id,
                                &offer.name,
                                0,
                                offer.size,
                                "failed",
                            );
                            break 'outer;
                        }
                    }
                }
                Ok(SessionCmd::Close) => {
                    let _ = session.send(&WireMessage::Goodbye {
                        reason: Some("session closed".into()),
                    });
                    break 'outer;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }

        // Stream the next batch of chunks for an accepted transfer. Bounded
        // per iteration so incoming messages (acks, pings, an opposite
        // transfer's chunks) are still read between batches.
        if let Some(transfer) = outgoing.as_mut() {
            if matches!(transfer.phase, SendPhase::Streaming) {
                let mut failure: Option<String> = None;
                for _ in 0..CHUNKS_PER_TICK {
                    match transfer.file.next_chunk() {
                        Ok(Some(chunk)) => {
                            if let Err(error) = session.send(&chunk) {
                                failure =
                                    Some(format!("the connection closed while sending: {error}"));
                                break;
                            }
                        }
                        Ok(None) => {
                            match session.send(&transfer.file.complete_message()) {
                                Ok(()) => transfer.phase = SendPhase::AwaitingResult,
                                Err(error) => {
                                    failure =
                                        Some(format!("could not finish the transfer: {error}"));
                                }
                            }
                            break;
                        }
                        Err(error) => {
                            failure = Some(format!("could not read the file: {error}"));
                            break;
                        }
                    }
                }
                let offer = transfer.file.offer().clone();
                let done = transfer.file.bytes_sent();
                let phase = if matches!(transfer.phase, SendPhase::AwaitingResult) {
                    "verifying"
                } else {
                    "transferring"
                };
                if let Some(error) = failure {
                    emit_transfer(
                        &app,
                        &peer_id,
                        &peer_name,
                        "send",
                        &offer.transfer_id,
                        &offer.name,
                        done,
                        offer.size,
                        "failed",
                    );
                    outgoing = None;
                    sending.store(false, Ordering::SeqCst);
                    eprintln!("pastepigeon: sending file to {peer_name} failed: {error}");
                    emit_toast(
                        &app,
                        "error",
                        &format!("Sending a file to {peer_name} failed: {error}"),
                    );
                    let _ = app.emit("refresh", ());
                    break 'outer;
                }
                emit_transfer(
                    &app,
                    &peer_id,
                    &peer_name,
                    "send",
                    &offer.transfer_id,
                    &offer.name,
                    done,
                    offer.size,
                    phase,
                );
            }
        }

        match session.try_recv::<WireMessage>() {
            Ok(Some(message)) => {
                if handle_peer_message(
                    &app,
                    &mut session,
                    &peer_id,
                    &peer_name,
                    supports_files,
                    message,
                    &mut receiver,
                    &mut outgoing,
                    &sending,
                    &mut last_progress,
                ) == ControlFlow::Break(())
                {
                    break 'outer;
                }
            }
            Ok(None) => thread::sleep(SESSION_POLL),
            Err(_) => break 'outer,
        }
    }

    // Drop any half-written incoming file and release the sending slot.
    let interrupted_receive = receiver
        .active_progress()
        .map(|(id, name, received, size)| (id.to_string(), name.to_string(), received, size));
    if let Some((transfer_id, name, received, size)) = interrupted_receive {
        emit_transfer(
            &app,
            &peer_id,
            &peer_name,
            "receive",
            &transfer_id,
            &name,
            received,
            size,
            "failed",
        );
    }
    receiver.cancel_active();
    if let Some(transfer) = outgoing.take() {
        let offer = transfer.file.offer();
        emit_transfer(
            &app,
            &peer_id,
            &peer_name,
            "send",
            &offer.transfer_id,
            &offer.name,
            transfer.file.bytes_sent(),
            offer.size,
            "failed",
        );
        sending.store(false, Ordering::SeqCst);
        emit_toast(
            &app,
            "warning",
            &format!("File transfer with {peer_name} was interrupted."),
        );
    }
    session.shutdown();
    state.sessions.lock_ok().remove_if(&peer_id, session_id);
    let _ = app.emit("refresh", ());
}

#[allow(clippy::too_many_arguments)]
fn handle_peer_message(
    app: &AppHandle,
    session: &mut Session,
    peer_id: &str,
    peer_name: &str,
    supports_files: bool,
    message: WireMessage,
    receiver: &mut FileReceiver,
    outgoing: &mut Option<OutgoingTransfer>,
    sending: &AtomicBool,
    last_progress: &mut Instant,
) -> ControlFlow<()> {
    let state = app.state::<AppState>();
    match message {
        WireMessage::ClipboardUpdate { item } => {
            let now = now_ms();
            let permissions = state
                .trust
                .lock_ok()
                .find_by_id(peer_id)
                .map(|device| device.permissions.clone());
            let Some(permissions) = permissions else {
                // The device was forgotten while the link was still open.
                let _ = session.send(&WireMessage::Goodbye {
                    reason: Some("device is no longer trusted".into()),
                });
                return ControlFlow::Break(());
            };

            let item_id = item.id.clone();
            let mut ack_status = AckStatus::Rejected;
            let mut ack_reason: Option<String> = None;
            let mut toast: Option<(&'static str, String)> = None;

            // Pausing sync leaves incoming items in history but stops them
            // from replacing whatever the user is doing on this PC's clipboard.
            let paused = state.settings.lock_ok().sync_paused;
            if !permissions.clipboard_sync {
                ack_reason = Some("clipboard sync is disabled for this device".into());
            } else {
                let (outcome, applied) = {
                    let mut engine = state.engine.lock_ok();
                    let outcome = engine.receive_remote(item.clone(), peer_id, now);
                    let applied = match &outcome {
                        // Remember the hash before writing the clipboard so the
                        // resulting OS change notification is not captured as a
                        // fresh local copy and echoed back to peers.
                        RemoteOutcome::Stored { item } if permissions.auto_apply && !paused => {
                            engine.note_applied_to_clipboard(item);
                            true
                        }
                        _ => false,
                    };
                    (outcome, applied)
                };

                match outcome {
                    RemoteOutcome::Stored { item } => {
                        ack_status = AckStatus::Stored;
                        if applied {
                            match crate::clipboard::write_text(&item.text) {
                                Ok(()) => {
                                    toast = Some(("info", format!("Copied from {peer_name}.")));
                                }
                                Err(error) => {
                                    // Keep engine state honest: the text is in
                                    // history but never reached the clipboard.
                                    state.engine.lock_ok().forget_clipboard_state();
                                    eprintln!(
                                        "pastepigeon: could not apply clipboard item: {error}"
                                    );
                                    toast = Some((
                                        "warning",
                                        format!(
                                            "Received from {peer_name}, but could not update the clipboard. It is saved in history."
                                        ),
                                    ));
                                }
                            }
                        } else if permissions.auto_apply && paused {
                            toast = Some((
                                "info",
                                format!(
                                    "Received from {peer_name} and saved to history (sync is paused)."
                                ),
                            ));
                        } else {
                            toast = Some((
                                "info",
                                format!("Received from {peer_name} and saved to history."),
                            ));
                        }
                        if let Err(error) = state.save_history() {
                            eprintln!("pastepigeon: {error}");
                        }
                    }
                    RemoteOutcome::Duplicate => {
                        ack_status = AckStatus::Duplicate;
                    }
                    RemoteOutcome::BlockedSensitive { reasons } => {
                        ack_status = AckStatus::BlockedSensitive;
                        ack_reason = Some(reasons.join(","));
                        toast = Some((
                            "warning",
                            format!("Blocked sensitive content from {peer_name}."),
                        ));
                    }
                    RemoteOutcome::Rejected { reason } => {
                        ack_status = AckStatus::Rejected;
                        eprintln!(
                            "pastepigeon: rejected clipboard item from {peer_name}: {reason}"
                        );
                        ack_reason = Some(reason);
                        toast = Some((
                            "warning",
                            format!("Rejected an invalid clipboard item from {peer_name}."),
                        ));
                    }
                }
            }

            if let Some((kind, message)) = toast {
                emit_toast(app, kind, &message);
            }
            let _ = app.emit("refresh", ());
            if session
                .send(&WireMessage::ClipboardAck {
                    item_id,
                    status: ack_status,
                    reason: ack_reason,
                })
                .is_err()
            {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        }
        WireMessage::ClipboardAck { status, reason, .. } => {
            let detail = reason
                .as_deref()
                .map(clean_reason)
                .filter(|r| !r.is_empty())
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            match status {
                AckStatus::BlockedSensitive => emit_toast(
                    app,
                    "warning",
                    &format!("{peer_name} blocked a sensitive item{detail}."),
                ),
                AckStatus::Rejected => emit_toast(
                    app,
                    "warning",
                    &format!("{peer_name} rejected an item{detail}."),
                ),
                AckStatus::Stored | AckStatus::Duplicate => {}
            }
            ControlFlow::Continue(())
        }
        WireMessage::FileOffer {
            transfer_id,
            name,
            size,
            blake3,
        } => {
            let permissions = state
                .trust
                .lock_ok()
                .find_by_id(peer_id)
                .map(|device| device.permissions.clone());
            let Some(permissions) = permissions else {
                // The device was forgotten while the link was still open.
                let _ = session.send(&WireMessage::Goodbye {
                    reason: Some("device is no longer trusted".into()),
                });
                return ControlFlow::Break(());
            };
            let offer = FileOffer {
                transfer_id: transfer_id.clone(),
                name: name.clone(),
                size,
                blake3,
            };
            let response = if supports_files {
                // Policy: accept automatically when this device allows files
                // from the peer (the per-device `receive_files` permission).
                receiver.handle_offer(&offer, permissions.receive_files)
            } else {
                // The peer never advertised `file_transfer_v1`; refuse without
                // writing anything or bothering the user.
                eprintln!("pastepigeon: refused unnegotiated file offer from {peer_name}");
                WireMessage::FileResponse {
                    transfer_id,
                    accepted: false,
                    reason: Some("file transfer is not supported by this connection".into()),
                }
            };
            match &response {
                WireMessage::FileResponse { accepted: true, .. } => {
                    emit_toast(
                        app,
                        "info",
                        &format!(
                            "Receiving {} from {peer_name}…",
                            display_name(&offer.name, 96)
                        ),
                    );
                    if let Some((id, name, received, size)) = receiver.active_progress() {
                        emit_transfer(
                            app,
                            peer_id,
                            peer_name,
                            "receive",
                            id,
                            name,
                            received,
                            size,
                            "transferring",
                        );
                    }
                }
                WireMessage::FileResponse {
                    accepted: false,
                    reason,
                    ..
                } if supports_files => {
                    let why = reason
                        .as_deref()
                        .map(clean_reason)
                        .filter(|r| !r.is_empty())
                        .unwrap_or_else(|| "declined".into());
                    emit_toast(
                        app,
                        "warning",
                        &format!(
                            "Declined {} from {peer_name}: {why}",
                            display_name(&offer.name, 96)
                        ),
                    );
                }
                _ => {}
            }
            if session.send(&response).is_err() {
                return ControlFlow::Break(());
            }
            let _ = app.emit("refresh", ());
            ControlFlow::Continue(())
        }
        WireMessage::FileChunk {
            transfer_id,
            index,
            data,
        } => {
            let before = receiver
                .active_progress()
                .map(|(id, name, received, size)| {
                    (id.to_string(), name.to_string(), received, size)
                });
            if let Some(abort) = receiver.handle_chunk(&transfer_id, index, &data) {
                if let Some((id, name, received, size)) = &before {
                    emit_transfer(
                        app, peer_id, peer_name, "receive", id, name, *received, *size, "failed",
                    );
                }
                if let WireMessage::FileResult {
                    ok: false, reason, ..
                } = &abort
                {
                    let why = reason.clone().unwrap_or_default();
                    eprintln!("pastepigeon: file transfer from {peer_name} failed: {why}");
                    emit_toast(
                        app,
                        "warning",
                        &format!(
                            "File transfer from {peer_name} failed: {}",
                            clean_reason(&why)
                        ),
                    );
                }
                if session.send(&abort).is_err() {
                    return ControlFlow::Break(());
                }
                let _ = app.emit("refresh", ());
            } else if let Some((id, name, received, size)) = receiver.active_progress() {
                if received == size || last_progress.elapsed() >= Duration::from_millis(80) {
                    *last_progress = Instant::now();
                    emit_transfer(
                        app,
                        peer_id,
                        peer_name,
                        "receive",
                        id,
                        name,
                        received,
                        size,
                        "transferring",
                    );
                }
            }
            ControlFlow::Continue(())
        }
        WireMessage::FileComplete { transfer_id } => {
            let before = receiver
                .active_progress()
                .map(|(id, name, received, size)| {
                    (id.to_string(), name.to_string(), received, size)
                });
            if let Some((id, name, _, size)) = &before {
                emit_transfer(
                    app,
                    peer_id,
                    peer_name,
                    "receive",
                    id,
                    name,
                    *size,
                    *size,
                    "verifying",
                );
            }
            let (result, saved) = receiver.handle_complete(&transfer_id);
            match &saved {
                Some(path) => {
                    let saved_name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if let Some((id, name, _, size)) = &before {
                        emit_transfer(
                            app,
                            peer_id,
                            peer_name,
                            "receive",
                            id,
                            if saved_name.is_empty() {
                                name
                            } else {
                                &saved_name
                            },
                            *size,
                            *size,
                            "done",
                        );
                    }
                    emit_toast(
                        app,
                        "success",
                        &format!(
                            "Saved {} from {peer_name} to the received folder.",
                            display_name(&saved_name, 96)
                        ),
                    );
                }
                None => {
                    if let Some((id, name, _, size)) = &before {
                        emit_transfer(
                            app, peer_id, peer_name, "receive", id, name, *size, *size, "failed",
                        );
                    }
                    if let WireMessage::FileResult {
                        ok: false, reason, ..
                    } = &result
                    {
                        let why = reason.clone().unwrap_or_default();
                        eprintln!("pastepigeon: file transfer from {peer_name} failed: {why}");
                        emit_toast(
                            app,
                            "warning",
                            &format!("File from {peer_name} wasn't saved: {}", clean_reason(&why)),
                        );
                    }
                }
            }
            if session.send(&result).is_err() {
                return ControlFlow::Break(());
            }
            let _ = app.emit("refresh", ());
            ControlFlow::Continue(())
        }
        WireMessage::FileResponse {
            transfer_id,
            accepted,
            reason,
        } => {
            let matches = outgoing
                .as_ref()
                .map(|transfer| transfer.file.offer().transfer_id == transfer_id)
                .unwrap_or(false);
            if !matches {
                return ControlFlow::Continue(());
            }
            let name = outgoing
                .as_ref()
                .map(|transfer| display_name(&transfer.file.offer().name, 96))
                .unwrap_or_else(|| "file".into());
            if !accepted {
                if let Some(transfer) = outgoing.take() {
                    let offer = transfer.file.offer();
                    emit_transfer(
                        app,
                        peer_id,
                        peer_name,
                        "send",
                        &offer.transfer_id,
                        &offer.name,
                        0,
                        offer.size,
                        "declined",
                    );
                }
                sending.store(false, Ordering::SeqCst);
                let why = reason
                    .as_deref()
                    .map(clean_reason)
                    .filter(|r| !r.is_empty());
                let suffix = why.map(|r| format!(": {r}")).unwrap_or_default();
                emit_toast(
                    app,
                    "warning",
                    &format!("{peer_name} declined {name}{suffix}"),
                );
                let _ = app.emit("refresh", ());
                return ControlFlow::Continue(());
            }

            // Accepted: switch to streaming; the loop above feeds the chunks
            // in bounded batches and finishes with `file_complete`.
            if let Some(transfer) = outgoing.as_mut() {
                transfer.phase = SendPhase::Streaming;
                let offer = transfer.file.offer();
                emit_transfer(
                    app,
                    peer_id,
                    peer_name,
                    "send",
                    &offer.transfer_id,
                    &offer.name,
                    0,
                    offer.size,
                    "transferring",
                );
            }
            emit_toast(app, "info", &format!("Sending {name} to {peer_name}…"));
            let _ = app.emit("refresh", ());
            ControlFlow::Continue(())
        }
        WireMessage::FileResult {
            transfer_id,
            ok,
            saved_name,
            reason,
        } => {
            let matches = outgoing
                .as_ref()
                .map(|transfer| transfer.file.offer().transfer_id == transfer_id)
                .unwrap_or(false);
            if !matches {
                return ControlFlow::Continue(());
            }
            let transfer = outgoing.take();
            sending.store(false, Ordering::SeqCst);
            if let Some(transfer) = &transfer {
                let offer = transfer.file.offer();
                if ok {
                    emit_transfer(
                        app,
                        peer_id,
                        peer_name,
                        "send",
                        &offer.transfer_id,
                        &offer.name,
                        offer.size,
                        offer.size,
                        "done",
                    );
                } else {
                    emit_transfer(
                        app,
                        peer_id,
                        peer_name,
                        "send",
                        &offer.transfer_id,
                        &offer.name,
                        transfer.file.bytes_sent(),
                        offer.size,
                        "failed",
                    );
                }
            }
            let name = transfer
                .as_ref()
                .map(|transfer| display_name(&transfer.file.offer().name, 96))
                .unwrap_or_else(|| "file".into());
            if ok {
                let saved = saved_name.as_deref().map(|value| display_name(value, 96));
                let detail = match saved {
                    Some(saved) if saved != name => format!(" as {saved}"),
                    _ => String::new(),
                };
                emit_toast(
                    app,
                    "success",
                    &format!("Sent {name} to {peer_name}{detail}."),
                );
            } else {
                let why = reason
                    .as_deref()
                    .map(clean_reason)
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| "the receiver reported an error".into());
                emit_toast(
                    app,
                    "warning",
                    &format!("{peer_name} couldn't save {name}: {why}"),
                );
            }
            let _ = app.emit("refresh", ());
            ControlFlow::Continue(())
        }
        WireMessage::Ping { nonce } => {
            if session.send(&WireMessage::Pong { nonce }).is_err() {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        }
        WireMessage::Pong { .. } => ControlFlow::Continue(()),
        WireMessage::Goodbye { .. } => ControlFlow::Break(()),
        // Handshake messages are only valid before admission.
        WireMessage::Hello { .. }
        | WireMessage::HelloAck { .. }
        | WireMessage::SasConfirm { .. } => ControlFlow::Continue(()),
    }
}

fn clean_reason(reason: &str) -> String {
    reason
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect()
}

/// Single-line, length-capped label for a file name in toasts. Never a path.
fn display_name(name: &str, max_chars: usize) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "file".into()
    } else {
        trimmed.to_string()
    }
}

/// Locally copied clipboard text was observed by the watcher thread.
pub fn handle_local_clipboard(app: &AppHandle, text: String) {
    let state = app.state::<AppState>();
    if state.settings.lock_ok().sync_paused {
        // Remember what is on the clipboard while paused so resuming sync
        // does not suddenly capture and broadcast old copies.
        state.engine.lock_ok().prime_clipboard(Some(&text));
        return;
    }
    let outcome = state.engine.lock_ok().capture_local(&text, now_ms());
    match outcome {
        CaptureOutcome::Stored { item } => {
            if let Err(error) = state.save_history() {
                eprintln!("pastepigeon: {error}");
            }
            broadcast_item(app, &item);
            let _ = app.emit("refresh", ());
        }
        CaptureOutcome::BlockedSensitive { .. } => {
            emit_toast(
                app,
                "warning",
                "Sensitive content wasn't saved or synced. Use Quick send to share it manually.",
            );
        }
        CaptureOutcome::TooLarge { bytes } => {
            emit_toast(
                app,
                "warning",
                &format!(
                    "Copied text is too large to sync ({} KiB; the limit is 64 KiB).",
                    bytes / 1024
                ),
            );
        }
        CaptureOutcome::Empty | CaptureOutcome::Unchanged => {}
    }
}

/// Queue a clipboard item for every connected peer with clipboard sync enabled.
/// Returns how many live sessions were queued.
pub fn broadcast_item(app: &AppHandle, item: &pigeon_core::ClipboardItem) -> usize {
    let state = app.state::<AppState>();
    let eligible: HashSet<String> = state
        .trust
        .lock_ok()
        .devices
        .iter()
        .filter(|device| device.permissions.clipboard_sync)
        .map(|device| device.device_id.clone())
        .collect();
    let targets: Vec<Sender<SessionCmd>> = {
        let registry = state.sessions.lock_ok();
        registry
            .sessions
            .values()
            .filter(|handle| eligible.contains(&handle.peer_id))
            .map(|handle| handle.tx.clone())
            .collect()
    };
    let mut queued = 0;
    for tx in targets {
        if tx
            .send(SessionCmd::Send(WireMessage::ClipboardUpdate {
                item: item.clone(),
            }))
            .is_ok()
        {
            queued += 1;
        }
    }
    queued
}

/// Remember the address (IP or hostname, with port) that worked for a trusted
/// device so the reconnect loop can redial it later.
fn remember_peer_addr(app: &AppHandle, device_id: &str, addr: &str) {
    let state = app.state::<AppState>();
    let changed = {
        let mut settings = state.settings.lock_ok();
        if settings.known_addrs.get(device_id).map(String::as_str) == Some(addr) {
            false
        } else {
            settings
                .known_addrs
                .insert(device_id.to_string(), addr.to_string());
            true
        }
    };
    if changed {
        if let Err(error) = state.save_settings() {
            eprintln!("pastepigeon: {error}");
        }
    }
}

/// Connect to a trusted device's host in the background. `addr` is a
/// validated `host:port` string — an IP literal, a VPN/Tailscale address or a
/// DNS hostname.
pub fn connect_trusted_async(app: AppHandle, device_id: String, addr: String) {
    let state = app.state::<AppState>();
    let identity = state.identity.lock_ok().clone();
    let trust: TrustStore = state.trust.lock_ok().clone();

    thread::spawn(move || {
        match connect_trusted_host(&addr, &device_id, &identity, &trust, now_ms()) {
            Ok(active) => {
                remember_peer_addr(&app, &device_id, &addr);
                let name = active.peer.name.clone();
                spawn_session(&app, active);
                emit_toast(
                    &app,
                    "success",
                    &format!("Secure link established with {name}."),
                );
            }
            Err(error) => {
                emit_toast(&app, "error", &format!("Could not connect: {error}"));
            }
        }
    });
}

/// Answer LAN discovery probes while discovery is enabled and the TCP
/// listener is up. The responder only announces this device's id, display
/// name and listen port; clipboard data and pairing tokens never leave the
/// encrypted session channel.
pub fn spawn_discovery_responder(app: AppHandle) {
    let port = app.state::<AppState>().settings.lock_ok().discovery_port;
    if port == 0 {
        return;
    }
    let provider_app = app.clone();
    let result =
        DiscoveryResponder::spawn_with(SocketAddr::from(([0, 0, 0, 0], port)), move || {
            let state = provider_app.state::<AppState>();
            let enabled = state.settings.lock_ok().lan_discovery;
            if !enabled {
                return None;
            }
            let listen_port = state.listen.lock_ok().local_addr?.port();
            let identity = state.identity.lock_ok().clone();
            Some(AnnouncementInfo {
                device_id: identity.device_id(),
                name: identity.name,
                listen_port,
            })
        });
    match result {
        Ok(responder) => {
            app.state::<AppState>()
                .discovery
                .lock_ok()
                .replace(responder);
        }
        Err(error) => {
            // Another instance or program may own the UDP port; discovery is
            // an optional convenience, so the app keeps working without it.
            eprintln!(
                "pastepigeon: LAN discovery responder unavailable on UDP port {port}: {error}"
            );
        }
    }
}

/// Dial a trusted device in the background on behalf of the auto-reconnect /
/// discovery loop. Failures are expected (the peer may be offline) and never
/// produce toasts or logs.
fn auto_connect(app: AppHandle, device_id: String, addr: String) {
    let state = app.state::<AppState>();
    let identity = state.identity.lock_ok().clone();
    let trust = state.trust.lock_ok().clone();
    thread::spawn(move || {
        let Ok(active) = connect_trusted_host(&addr, &device_id, &identity, &trust, now_ms())
        else {
            return;
        };
        let state = app.state::<AppState>();
        // The user may have forgotten the device meanwhile.
        if state.trust.lock_ok().find_by_id(&device_id).is_none() {
            let mut session = active.session;
            let _ = session.send(&WireMessage::Goodbye {
                reason: Some("device is no longer trusted".into()),
            });
            session.shutdown();
            return;
        }
        remember_peer_addr(&app, &device_id, &addr);
        let name = active.peer.name.clone();
        spawn_session(&app, active);
        emit_toast(&app, "success", &format!("Reconnected to {name}."));
    });
}

/// Quietly reconnect to offline trusted devices. Candidate addresses come
/// from LAN discovery answers (when enabled) and from addresses remembered
/// after earlier successful connections — including VPN addresses or DNS
/// hostnames used for far-from-home pairing. Both are only hints:
/// `connect_trusted_host` always authenticates the peer against the pinned
/// static key in the trust store, and discovery answers are filtered to
/// trusted device ids.
pub fn spawn_reconnect_loop(app: AppHandle) {
    thread::spawn(move || {
        // Let startup finish before dialling.
        thread::sleep(Duration::from_secs(2));
        let mut last_attempt: HashMap<String, u64> = HashMap::new();
        let mut browser: Option<DiscoveryBrowser> = None;
        loop {
            let state = app.state::<AppState>();
            let (auto_reconnect, lan_discovery, discovery_port, known) = {
                let settings = state.settings.lock_ok();
                (
                    settings.auto_reconnect,
                    settings.lan_discovery,
                    settings.discovery_port,
                    settings.known_addrs.clone(),
                )
            };

            // Probe the LAN for trusted devices. The browser socket is bound
            // lazily and rebound if the configured UDP port changes.
            let mut discovered: HashMap<String, String> = HashMap::new();
            if auto_reconnect && lan_discovery && discovery_port != 0 {
                if browser.as_ref().map(DiscoveryBrowser::discovery_port) != Some(discovery_port) {
                    browser = DiscoveryBrowser::bind(discovery_port).ok();
                }
                if let Some(browser) = browser.as_ref() {
                    let self_id = state.identity.lock_ok().device_id();
                    let _ = browser.probe();
                    let deadline = Instant::now() + Duration::from_millis(DISCOVERY_WAIT_MS);
                    loop {
                        let trust = state.trust.lock_ok().clone();
                        for peer in browser.drain_trusted(&self_id, &trust) {
                            discovered
                                .entry(peer.device_id)
                                .or_insert_with(|| peer.addr.to_string());
                        }
                        if Instant::now() >= deadline {
                            break;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                }
            }

            if auto_reconnect {
                let trust = state.trust.lock_ok().clone();
                let online: HashSet<String> =
                    state.sessions.lock_ok().sessions.keys().cloned().collect();
                let now = now_ms();
                last_attempt.retain(|device_id, _| trust.find_by_id(device_id).is_some());
                for device in &trust.devices {
                    if online.contains(&device.device_id) {
                        continue;
                    }
                    // Discovery answers win over remembered addresses: the LAN
                    // address is current, a remembered hostname/VPN address is
                    // the fallback for devices that are away from home.
                    let addr = discovered
                        .get(&device.device_id)
                        .cloned()
                        .or_else(|| known.get(&device.device_id).cloned());
                    let Some(addr) = addr else {
                        continue;
                    };
                    let last = last_attempt.get(&device.device_id).copied().unwrap_or(0);
                    if now.saturating_sub(last) < RECONNECT_RETRY_MS {
                        continue;
                    }
                    last_attempt.insert(device.device_id.clone(), now);
                    auto_connect(app.clone(), device.device_id.clone(), addr);
                }
            }
            thread::sleep(RECONNECT_TICK);
        }
    });
}

/// Close a live session and remove it from the registry (used when a device
/// is forgotten).
pub fn close_peer_session(state: &AppState, device_id: &str) {
    let mut registry = state.sessions.lock_ok();
    registry.close_peer(device_id);
    registry.sessions.remove(device_id);
}

pub fn emit_toast(app: &AppHandle, kind: &'static str, message: &str) {
    let _ = app.emit(
        "toast",
        ToastEvent {
            kind,
            message: message.to_string(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(name: &str, ip: &str) -> LanInterface {
        LanInterface {
            name: name.to_string(),
            ip: ip.parse().unwrap(),
        }
    }

    #[test]
    fn prefers_physical_wifi_over_virtual_and_route_adapters() {
        let interfaces = vec![
            iface("vEthernet (WSL (Hyper-V firewall))", "172.24.16.1"),
            iface("VMware Network Adapter VMnet8", "192.168.146.1"),
            iface("Tailscale", "100.101.102.103"),
            iface("Ethernet", "10.0.0.8"),
            iface("Wi-Fi", "192.168.1.42"),
        ];
        // The default route currently points at the WSL virtual switch.
        let ranked = rank_lan_ips(&interfaces, Some("172.24.16.1".parse().unwrap()));
        // Within the virtual group, private-range adapters rank ahead of the
        // carrier-grade-NAT Tailscale overlay; none of them beat real Wi-Fi or
        // wired adapters.
        assert_eq!(
            ranked,
            vec![
                "192.168.1.42".parse::<Ipv4Addr>().unwrap(),
                "10.0.0.8".parse().unwrap(),
                "172.24.16.1".parse().unwrap(),
                "192.168.146.1".parse().unwrap(),
                "100.101.102.103".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn route_match_breaks_ties_between_equivalent_adapters() {
        let interfaces = vec![
            iface("Ethernet", "192.168.1.10"),
            iface("Ethernet 2", "192.168.1.11"),
        ];
        let ranked = rank_lan_ips(&interfaces, Some("192.168.1.11".parse().unwrap()));
        assert_eq!(
            ranked,
            vec![
                "192.168.1.11".parse::<Ipv4Addr>().unwrap(),
                "192.168.1.10".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn drops_unusable_addresses_and_deduplicates() {
        let interfaces = vec![
            iface("Ethernet", "127.0.0.1"),
            iface("Ethernet 2", "169.254.10.3"),
            iface("Ethernet 3", "0.0.0.0"),
            iface("Ethernet 4", "224.0.0.1"),
            iface("Ethernet 5", "192.168.0.7"),
            iface("Wi-Fi", "192.168.0.7"),
        ];
        let ranked = rank_lan_ips(&interfaces, None);
        assert_eq!(ranked, vec!["192.168.0.7".parse::<Ipv4Addr>().unwrap()]);
    }

    #[test]
    fn lan_addrs_always_returns_at_least_one_candidate() {
        let addrs = lan_addrs(47825);
        assert!(!addrs.is_empty());
        assert!(addrs.iter().all(|addr| addr.port() == 47825));
    }

    #[test]
    fn classifies_vpn_wifi_wired_virtual_and_cgnat_adapters() {
        assert_eq!(
            classify_interface("Tailscale", "100.64.0.1".parse().unwrap()),
            "vpn"
        );
        assert_eq!(
            classify_interface("wg0", "10.8.0.2".parse().unwrap()),
            "vpn"
        );
        assert_eq!(
            classify_interface("ZeroTier One [abc]", "10.147.20.1".parse().unwrap()),
            "vpn"
        );
        // Tailscale's CGNAT range is recognised even on an oddly named adapter.
        assert_eq!(
            classify_interface("Ethernet 9", "100.101.102.103".parse().unwrap()),
            "vpn"
        );
        assert_eq!(
            classify_interface("OpenVPN TAP-Windows6", "10.8.0.6".parse().unwrap()),
            "vpn"
        );
        assert_eq!(
            classify_interface("NordLynx", "10.5.0.2".parse().unwrap()),
            "vpn"
        );

        assert_eq!(
            classify_interface("Wi-Fi", "192.168.1.42".parse().unwrap()),
            "wifi"
        );
        assert_eq!(
            classify_interface("WLAN", "192.168.1.43".parse().unwrap()),
            "wifi"
        );
        assert_eq!(
            classify_interface("Ethernet", "10.0.0.8".parse().unwrap()),
            "wired"
        );
        assert_eq!(
            classify_interface(
                "vEthernet (WSL (Hyper-V firewall))",
                "172.24.16.1".parse().unwrap()
            ),
            "virtual"
        );
        assert_eq!(
            classify_interface(
                "VMware Network Adapter VMnet8",
                "192.168.146.1".parse().unwrap()
            ),
            "virtual"
        );
        assert_eq!(
            classify_interface("Docker Bridge", "172.17.0.1".parse().unwrap()),
            "virtual"
        );
        assert_eq!(
            classify_interface("Some Odd Adapter", "192.168.50.2".parse().unwrap()),
            "other"
        );
    }

    #[test]
    fn far_candidates_put_vpn_first_and_flag_it_recommended() {
        let interfaces = vec![
            iface("vEthernet (WSL (Hyper-V firewall))", "172.24.16.1"),
            iface("VMware Network Adapter VMnet8", "192.168.146.1"),
            iface("Ethernet", "10.0.0.8"),
            iface("Wi-Fi", "192.168.1.42"),
            iface("Tailscale", "100.101.102.103"),
            iface("WireGuard Tunnel", "10.9.0.2"),
        ];
        let candidates = build_network_candidates(
            &interfaces,
            Some("172.24.16.1".parse().unwrap()),
            47823,
            Some(47825),
        );
        let ips: Vec<&str> = candidates.iter().map(|c| c.ip.as_str()).collect();
        assert_eq!(
            ips,
            vec![
                "10.9.0.2",        // WireGuard VPN
                "100.101.102.103", // Tailscale (CGNAT class)
                "192.168.1.42",    // Wi-Fi
                "10.0.0.8",        // Ethernet
                "172.24.16.1",     // virtual, private
                "192.168.146.1",   // virtual
            ]
        );
        assert_eq!(candidates[0].kind, "vpn");
        assert!(candidates[0].recommended && candidates[1].recommended);
        assert!(candidates[2..].iter().all(|c| !c.recommended));
        assert_eq!(candidates[0].pair_addr, "10.9.0.2:47823");
        assert_eq!(
            candidates[0].web_url.as_deref(),
            Some("http://10.9.0.2:47825")
        );
        assert_eq!(candidates[0].name, "WireGuard Tunnel");
        // Virtual adapters never outrank real Wi-Fi/wired ones in far mode.
        let wifi_pos = ips.iter().position(|ip| *ip == "192.168.1.42").unwrap();
        let virtual_pos = ips.iter().position(|ip| *ip == "172.24.16.1").unwrap();
        assert!(wifi_pos < virtual_pos);
    }

    #[test]
    fn far_candidates_dedupe_drop_unusable_and_omit_web_url_without_server() {
        let interfaces = vec![
            iface("Ethernet", "127.0.0.1"),
            iface("Ethernet 2", "169.254.10.3"),
            iface("Ethernet 3", "0.0.0.0"),
            iface("Ethernet 4", "224.0.0.1"),
            iface("Ethernet 5", "192.168.0.7"),
            iface("Wi-Fi", "192.168.0.7"),
        ];
        let candidates = build_network_candidates(&interfaces, None, 47823, None);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].ip, "192.168.0.7");
        // The duplicate IP is kept once, attributed to the higher-ranked
        // (Wi-Fi) adapter that reported it.
        assert_eq!(candidates[0].kind, "wifi");
        assert_eq!(candidates[0].name, "Wi-Fi");
        assert_eq!(candidates[0].web_url, None);
        assert!(!candidates[0].recommended);
    }

    #[test]
    fn far_candidates_fall_back_to_loopback_only_when_nothing_usable_exists() {
        let interfaces = vec![iface("Ethernet", "127.0.0.1")];
        let candidates = build_network_candidates(&interfaces, None, 47823, Some(47825));
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].kind, "loopback");
        assert_eq!(candidates[0].ip, "127.0.0.1");
        assert_eq!(candidates[0].name, "Loopback");
        assert_eq!(candidates[0].pair_addr, "127.0.0.1:47823");
        assert_eq!(
            candidates[0].web_url.as_deref(),
            Some("http://127.0.0.1:47825")
        );
        assert!(!candidates[0].recommended);

        // And the live helper still returns at least one usable entry.
        let live = network_candidates(47823, None);
        assert!(!live.is_empty());
        assert!(live.iter().all(|c| c.pair_addr.ends_with(":47823")));
        assert!(live.iter().all(|c| c.web_url.is_none()));
    }
}
