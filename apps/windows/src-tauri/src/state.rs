//! Shared application state, persistence and status snapshot building.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};

use pigeon_core::discovery::{DiscoveryResponder, DEFAULT_DISCOVERY_PORT};
use pigeon_core::history::{History, DEFAULT_MAX_ENTRIES};
use pigeon_core::identity::{Identity, Platform};
use pigeon_core::protocol::WireMessage;
use pigeon_core::sync::{SensitivePolicy, SyncEngine, SyncPolicy};
use pigeon_core::transfer::OutgoingFile;
use pigeon_core::{now_ms, PairingOffer, TrustStore, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};

use crate::dto::{DeviceDto, PairingInfoDto, PeerDto, SettingsDto, StatusDto, WebCandidateDto};

pub const DEFAULT_LISTEN_PORT: u16 = 47823;
pub const DEFAULT_WEB_PORT: u16 = 47825;

/// Lock a mutex, recovering the data if another thread panicked while holding it.
pub trait LockExt<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T>;
}

impl<T> LockExt<T> for Mutex<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn default_listen_port() -> u16 {
    DEFAULT_LISTEN_PORT
}

fn default_true() -> bool {
    true
}

fn default_discovery_port() -> u16 {
    DEFAULT_DISCOVERY_PORT
}

fn default_web_port() -> u16 {
    DEFAULT_WEB_PORT
}

/// Persisted appearance preference (`settings.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeSetting {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeSetting {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// User-adjustable settings persisted to `settings.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_listen_port")]
    pub listen_port: u16,
    #[serde(default)]
    pub sensitive_policy: SensitivePolicy,
    /// `0` means "keep forever".
    #[serde(default)]
    pub retention_days: u32,
    /// When true, copies on this PC are not captured/synced and received items
    /// are only stored in history, never auto-applied to the clipboard.
    #[serde(default)]
    pub sync_paused: bool,
    /// Quietly redial trusted devices whose last known address was remembered.
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
    /// Last address a trusted device was reachable at (device id → IP:port).
    #[serde(default)]
    pub known_addrs: BTreeMap<String, String>,
    /// Answer LAN discovery probes and probe the LAN for trusted devices.
    #[serde(default = "default_true")]
    pub lan_discovery: bool,
    /// UDP port used for LAN discovery probes and announcements (`0` disables).
    #[serde(default = "default_discovery_port")]
    pub discovery_port: u16,
    /// Serve the phone web client over plain HTTP on the LAN.
    #[serde(default = "default_true")]
    pub web_enabled: bool,
    /// Port for the phone web client (`0` disables).
    #[serde(default = "default_web_port")]
    pub web_port: u16,
    /// Appearance preference (system / light / dark).
    #[serde(default)]
    pub theme: ThemeSetting,
    /// Last far-from-home reachable address (`host:port`) used for pairing.
    /// Empty means "use this PC's best detected address (VPN/overlay first)".
    #[serde(default)]
    pub remote_host: String,
    /// Last far-from-home phone web URL (`https://…` or `http://…`). Empty
    /// means "use LAN addresses".
    #[serde(default)]
    pub remote_web_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen_port: DEFAULT_LISTEN_PORT,
            sensitive_policy: SensitivePolicy::Block,
            retention_days: 0,
            sync_paused: false,
            auto_reconnect: true,
            known_addrs: BTreeMap::new(),
            lan_discovery: true,
            discovery_port: DEFAULT_DISCOVERY_PORT,
            web_enabled: true,
            web_port: DEFAULT_WEB_PORT,
            theme: ThemeSetting::System,
            remote_host: String::new(),
            remote_web_url: String::new(),
        }
    }
}

impl Settings {
    pub fn load_or_default(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|e| format!("reading settings: {e}"))?;
        serde_json::from_str(&raw).map_err(|e| format!("parsing settings: {e}"))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| format!("saving settings: {e}"))
    }

    pub fn sync_policy(&self) -> SyncPolicy {
        SyncPolicy {
            sensitive: self.sensitive_policy,
            max_history_entries: DEFAULT_MAX_ENTRIES,
            retention_ms: retention_ms_from_days(self.retention_days),
        }
    }

    pub fn sensitive_policy_label(&self) -> &'static str {
        match self.sensitive_policy {
            SensitivePolicy::Block => "block",
            SensitivePolicy::Allow => "allow",
        }
    }
}

pub fn retention_ms_from_days(days: u32) -> Option<u64> {
    if days == 0 {
        None
    } else {
        Some(u64::from(days) * 24 * 60 * 60 * 1000)
    }
}

#[derive(Debug, Clone)]
pub struct DataPaths {
    pub dir: PathBuf,
    pub identity: PathBuf,
    pub trust: PathBuf,
    pub history: PathBuf,
    pub settings: PathBuf,
}

impl DataPaths {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            identity: dir.join("identity.json"),
            trust: dir.join("trust.json"),
            history: dir.join("history.json"),
            settings: dir.join("settings.json"),
            dir,
        }
    }

    /// Folder where files received from trusted devices are saved after their
    /// size and BLAKE3 digest have been verified.
    pub fn received_dir(&self) -> PathBuf {
        self.dir.join("received")
    }
}

/// The open pairing window: the cryptographic offer plus its QR rendering.
pub struct ActiveOffer {
    pub offer: PairingOffer,
    pub uri: String,
    pub qr_svg: String,
    /// Phone-web pairing links for every candidate address, best first.
    pub web_candidates: Vec<WebCandidateDto>,
    /// Whether the window was opened for a device that is not on the same LAN.
    pub far_from_home: bool,
}

/// Commands sent to a live session thread.
pub enum SessionCmd {
    Send(WireMessage),
    /// Offer `file` to the peer and drive the chunked transfer on this session.
    SendFile(OutgoingFile),
    Close,
}

#[derive(Debug, Clone)]
pub struct SessionHandle {
    pub session_id: u64,
    pub peer_id: String,
    pub name: String,
    pub platform: Platform,
    pub connected_at_ms: u64,
    /// Whether the peer advertised `file_transfer_v1` during the handshake.
    pub supports_files: bool,
    /// True while a file from this PC is being offered/sent on the session.
    pub sending_file: Arc<AtomicBool>,
    pub tx: Sender<SessionCmd>,
}

#[derive(Debug, Default)]
pub struct SessionRegistry {
    pub sessions: HashMap<String, SessionHandle>,
}

impl SessionRegistry {
    pub fn remove_if(&mut self, peer_id: &str, session_id: u64) {
        let matches = self
            .sessions
            .get(peer_id)
            .map(|handle| handle.session_id == session_id)
            .unwrap_or(false);
        if matches {
            self.sessions.remove(peer_id);
        }
    }

    pub fn close_peer(&mut self, peer_id: &str) {
        if let Some(handle) = self.sessions.get(peer_id) {
            let _ = handle.tx.send(SessionCmd::Close);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ListenState {
    /// Address actually bound on this machine (`0.0.0.0:<port>`).
    pub local_addr: Option<SocketAddr>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WebListenState {
    pub local_addr: Option<SocketAddr>,
    /// Primary URL (first candidate), kept for convenience.
    pub url: Option<String>,
    /// Every candidate base URL (`http://<lan-ip>:<port>/`), best first.
    pub urls: Vec<String>,
    pub error: Option<String>,
}

pub struct AppState {
    pub paths: DataPaths,
    pub identity: Mutex<Identity>,
    pub trust: Mutex<TrustStore>,
    pub engine: Mutex<SyncEngine>,
    pub settings: Mutex<Settings>,
    pub pairing: Mutex<Option<ActiveOffer>>,
    pub sessions: Mutex<SessionRegistry>,
    pub listen: Mutex<ListenState>,
    pub web: Mutex<WebListenState>,
    /// Pending SAS prompts: prompt id -> channel that receives the user's answer.
    pub pending_pairing: Mutex<HashMap<u64, Sender<bool>>>,
    pub next_prompt_id: AtomicU64,
    pub next_session_id: AtomicU64,
    pub active_admissions: AtomicU64,
    pub pairing_busy: std::sync::atomic::AtomicBool,
    /// Keeps the LAN discovery responder thread alive for the app's lifetime.
    pub discovery: Mutex<Option<DiscoveryResponder>>,
}

pub fn default_device_name() -> String {
    for key in ["PIGEON_DEVICE_NAME", "COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "Windows PC".to_string()
}

impl AppState {
    pub fn load(dir: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&dir).map_err(|e| format!("creating data folder: {e}"))?;
        let paths = DataPaths::new(dir);
        let identity =
            Identity::load_or_create(&paths.identity, &default_device_name(), Platform::Windows)
                .map_err(|e| format!("loading device identity: {e}"))?;
        let trust = TrustStore::load_or_default(&paths.trust)
            .map_err(|e| format!("loading trust store: {e}"))?;
        let settings = Settings::load_or_default(&paths.settings)?;
        let policy = settings.sync_policy();
        let history = History::load_or_default(&paths.history, policy.max_history_entries)
            .map_err(|e| format!("loading history: {e}"))?;
        let engine = SyncEngine::from_identity(&identity, history, policy);

        Ok(Self {
            paths,
            identity: Mutex::new(identity),
            trust: Mutex::new(trust),
            engine: Mutex::new(engine),
            settings: Mutex::new(settings),
            pairing: Mutex::new(None),
            sessions: Mutex::new(SessionRegistry::default()),
            listen: Mutex::new(ListenState::default()),
            web: Mutex::new(WebListenState::default()),
            pending_pairing: Mutex::new(HashMap::new()),
            next_prompt_id: AtomicU64::new(1),
            next_session_id: AtomicU64::new(1),
            active_admissions: AtomicU64::new(0),
            pairing_busy: std::sync::atomic::AtomicBool::new(false),
            discovery: Mutex::new(None),
        })
    }

    pub fn save_identity(&self) -> Result<(), String> {
        let snapshot = self.identity.lock_ok().clone();
        snapshot
            .save(&self.paths.identity)
            .map_err(|e| format!("saving identity: {e}"))
    }

    pub fn save_trust(&self) -> Result<(), String> {
        let snapshot = self.trust.lock_ok().clone();
        snapshot
            .save(&self.paths.trust)
            .map_err(|e| format!("saving trust store: {e}"))
    }

    pub fn save_history(&self) -> Result<(), String> {
        let snapshot = self.engine.lock_ok().history().clone();
        snapshot
            .save(&self.paths.history)
            .map_err(|e| format!("saving history: {e}"))
    }

    pub fn save_settings(&self) -> Result<(), String> {
        let snapshot = self.settings.lock_ok().clone();
        snapshot.save(&self.paths.settings)
    }
}

/// Resolve every pending pairing prompt as declined so blocked admission
/// threads wake up and unblock the listener.
pub fn cancel_pending_pairing(state: &AppState) {
    let pending: Vec<Sender<bool>> = {
        let mut map = state.pending_pairing.lock_ok();
        map.drain().map(|(_, tx)| tx).collect()
    };
    for tx in pending {
        let _ = tx.send(false);
    }
}

/// Build the snapshot the frontend polls and receives after mutations.
pub fn build_status(state: &AppState) -> StatusDto {
    let identity = state.identity.lock_ok().clone();
    let trust = state.trust.lock_ok().clone();
    let settings = state.settings.lock_ok().clone();
    let history_count = state.engine.lock_ok().history().len();
    let listen = state.listen.lock_ok().clone();
    let now = now_ms();

    // Expire stale pairing windows (and wake any prompt still waiting on one).
    let stale = {
        let guard = state.pairing.lock_ok();
        guard
            .as_ref()
            .map(|active| active.offer.used || active.offer.is_expired(now))
            .unwrap_or(false)
    };
    if stale {
        *state.pairing.lock_ok() = None;
        cancel_pending_pairing(state);
    }

    let pairing = {
        let guard = state.pairing.lock_ok();
        guard.as_ref().map(|active| {
            let web_url = active.web_candidates.first().map(|c| c.url.clone());
            let web_qr_svg = active.web_candidates.first().and_then(|c| c.qr_svg.clone());
            PairingInfoDto {
                uri: active.uri.clone(),
                qr_svg: active.qr_svg.clone(),
                web_url,
                web_qr_svg,
                web_candidates: active.web_candidates.clone(),
                host: active.offer.host.clone(),
                expires_in_ms: active.offer.remaining_ms(now),
                name: active.offer.name.clone(),
                far_from_home: active.far_from_home,
            }
        })
    };

    let peers: Vec<PeerDto> = {
        let registry = state.sessions.lock_ok();
        let mut list: Vec<PeerDto> = registry
            .sessions
            .values()
            .map(|handle| PeerDto {
                device_id: handle.peer_id.clone(),
                name: handle.name.clone(),
                platform: handle.platform.as_str().to_string(),
                connected_at_ms: handle.connected_at_ms,
                supports_files: handle.supports_files,
                sending_file: handle.sending_file.load(Ordering::Relaxed),
            })
            .collect();
        list.sort_by_key(|peer| peer.connected_at_ms);
        list
    };
    let online: HashSet<&str> = peers.iter().map(|peer| peer.device_id.as_str()).collect();
    let devices: Vec<DeviceDto> = trust
        .devices
        .iter()
        .map(|device| DeviceDto::from_trusted(device, online.contains(device.device_id.as_str())))
        .collect();

    let web = state.web.lock_ok().clone();
    StatusDto {
        device_id: identity.device_id(),
        device_name: identity.name.clone(),
        platform: identity.platform.as_str().to_string(),
        listen_addr: listen.local_addr.map(|addr| addr.to_string()),
        listen_error: listen.error,
        listen_port: settings.listen_port,
        pairing,
        peers,
        devices,
        history_count,
        settings: SettingsDto {
            listen_port: settings.listen_port,
            sensitive_policy: settings.sensitive_policy_label().to_string(),
            retention_days: settings.retention_days,
            sync_paused: settings.sync_paused,
            auto_reconnect: settings.auto_reconnect,
            lan_discovery: settings.lan_discovery,
            autostart: crate::autostart::is_enabled(),
            web_enabled: settings.web_enabled,
            web_port: settings.web_port,
            theme: settings.theme.as_str().to_string(),
            remote_host: settings.remote_host.clone(),
            remote_web_url: settings.remote_web_url.clone(),
        },
        data_dir: state.paths.dir.display().to_string(),
        received_dir: state.paths.received_dir().display().to_string(),
        web_url: web.url,
        web_urls: web.urls,
        web_error: web.error,
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol: PROTOCOL_VERSION.to_string(),
    }
}

/// Bind the listening socket from the configured port. Errors are recorded
/// in `state.listen` so the UI can show an honest explanation.
pub fn bind_listener(state: &AppState) -> Option<std::net::TcpListener> {
    let port = state.settings.lock_ok().listen_port;
    match std::net::TcpListener::bind(("0.0.0.0", port)) {
        Ok(listener) => {
            let local = listener.local_addr().ok();
            let mut listen = state.listen.lock_ok();
            listen.local_addr = local;
            listen.error = None;
            println!("pastepigeon: listening on 0.0.0.0:{port}");
            Some(listener)
        }
        Err(error) => {
            let message = format!(
                "Could not listen on port {port} ({error}). Another PastePigeon instance may already be running."
            );
            let mut listen = state.listen.lock_ok();
            listen.local_addr = None;
            listen.error = Some(message.clone());
            eprintln!("pastepigeon: {message}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settings_files_default_new_fields() {
        let settings: Settings = serde_json::from_str(r#"{"listen_port": 47823}"#).unwrap();
        assert_eq!(settings.theme, ThemeSetting::System);
        assert!(settings.web_enabled);
        assert_eq!(settings.web_port, DEFAULT_WEB_PORT);
        assert!(settings.remote_host.is_empty());
        assert!(settings.remote_web_url.is_empty());
    }

    #[test]
    fn theme_parse_accepts_only_known_values() {
        assert_eq!(ThemeSetting::parse("system"), Some(ThemeSetting::System));
        assert_eq!(ThemeSetting::parse("light"), Some(ThemeSetting::Light));
        assert_eq!(ThemeSetting::parse("dark"), Some(ThemeSetting::Dark));
        assert_eq!(ThemeSetting::parse("Dark"), None);
        assert_eq!(ThemeSetting::parse("neon"), None);
    }
}
