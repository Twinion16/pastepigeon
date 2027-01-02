//! Data-transfer objects returned by Tauri commands and emitted as events.
//!
//! Field names are `snake_case` to match `apps/windows/src/types.ts`.

use pigeon_core::history::{EntrySource, HistoryEntry};
use pigeon_core::model::ContentKind;
use pigeon_core::{DevicePermissions, TrustedDevice};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DevicePermissionsDto {
    pub clipboard_sync: bool,
    pub auto_apply: bool,
    pub receive_files: bool,
}

impl From<&DevicePermissions> for DevicePermissionsDto {
    fn from(value: &DevicePermissions) -> Self {
        Self {
            clipboard_sync: value.clipboard_sync,
            auto_apply: value.auto_apply,
            receive_files: value.receive_files,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceDto {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub paired_at_ms: u64,
    pub online: bool,
    pub permissions: DevicePermissionsDto,
}

impl DeviceDto {
    pub fn from_trusted(device: &TrustedDevice, online: bool) -> Self {
        Self {
            device_id: device.device_id.clone(),
            name: device.name.clone(),
            platform: device.platform.as_str().to_string(),
            paired_at_ms: device.paired_at_ms,
            online,
            permissions: DevicePermissionsDto::from(&device.permissions),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PeerDto {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub connected_at_ms: u64,
    /// Whether this live session negotiated the `file_transfer_v1` extension.
    pub supports_files: bool,
    /// Whether a file from this PC is currently being sent on this session.
    pub sending_file: bool,
}

/// One candidate phone-web pairing link plus its QR code (if QR generation
/// succeeded). The UI lets the user pick another address when a PC has
/// multiple network adapters.
#[derive(Debug, Clone, Serialize)]
pub struct WebCandidateDto {
    pub url: String,
    pub qr_svg: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairingInfoDto {
    pub uri: String,
    pub qr_svg: String,
    /// Primary phone-web link and QR (first candidate).
    pub web_url: Option<String>,
    pub web_qr_svg: Option<String>,
    /// Every candidate phone-web link, best address first.
    pub web_candidates: Vec<WebCandidateDto>,
    pub host: String,
    pub expires_in_ms: u64,
    pub name: String,
    /// True when this pairing window advertises a far-from-home address.
    pub far_from_home: bool,
}

/// One network interface address the user can advertise when pairing with a
/// device that is not on the same Wi-Fi (VPN/overlay first, then physical).
#[derive(Debug, Clone, Serialize)]
pub struct NetworkCandidateDto {
    /// Interface display name as reported by the OS.
    pub name: String,
    /// `"vpn"`, `"wifi"`, `"wired"`, `"virtual"`, `"other"` or `"loopback"`.
    pub kind: String,
    pub ip: String,
    /// `ip:listen_port` to paste into another device's manual connect field.
    pub pair_addr: String,
    /// `http://ip:web_port` when the phone web server is running.
    pub web_url: Option<String>,
    /// True for VPN/overlay addresses (Tailscale, WireGuard, ZeroTier, …).
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsDto {
    pub listen_port: u16,
    pub sensitive_policy: String,
    pub retention_days: u32,
    pub sync_paused: bool,
    pub auto_reconnect: bool,
    pub lan_discovery: bool,
    /// Read from the Windows Run registry key, not from `settings.json`.
    pub autostart: bool,
    pub web_enabled: bool,
    pub web_port: u16,
    /// `"system"`, `"light"` or `"dark"` (persisted in `settings.json`).
    pub theme: String,
    /// Last far-from-home address (`host:port`) used for pairing, or empty.
    pub remote_host: String,
    /// Last far-from-home phone web URL (`https://…`), or empty.
    pub remote_web_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusDto {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub listen_addr: Option<String>,
    pub listen_error: Option<String>,
    pub listen_port: u16,
    pub pairing: Option<PairingInfoDto>,
    pub peers: Vec<PeerDto>,
    pub devices: Vec<DeviceDto>,
    pub history_count: usize,
    pub settings: SettingsDto,
    pub data_dir: String,
    /// Folder where verified incoming files are saved.
    pub received_dir: String,
    pub web_url: Option<String>,
    /// Every candidate phone-web base URL, best first.
    pub web_urls: Vec<String>,
    pub web_error: Option<String>,
    pub version: String,
    pub protocol: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryDto {
    pub id: String,
    pub text: String,
    pub kind: ContentKind,
    pub origin_device_id: String,
    pub origin_device_name: String,
    /// `"local"` or `"remote"`.
    pub source: String,
    pub source_device_name: Option<String>,
    pub created_at_ms: u64,
    pub received_at_ms: u64,
    pub pinned: bool,
    pub favorite: bool,
    pub collection: Option<String>,
    pub byte_len: usize,
}

impl HistoryDto {
    pub fn from_entry(entry: &HistoryEntry) -> Self {
        let (source, source_device_name) = match &entry.source {
            EntrySource::Local => ("local".to_string(), None),
            EntrySource::Remote { device_name, .. } => {
                ("remote".to_string(), Some(device_name.clone()))
            }
        };
        let item = &entry.item;
        Self {
            id: item.id.clone(),
            text: item.text.clone(),
            kind: item.kind,
            origin_device_id: item.origin_device_id.clone(),
            origin_device_name: item.origin_device_name.clone(),
            source,
            source_device_name,
            created_at_ms: item.created_at_ms,
            received_at_ms: entry.received_at_ms,
            pinned: entry.pinned,
            favorite: entry.favorite,
            collection: entry.collection.clone(),
            byte_len: item.text.len(),
        }
    }
}

/// Emitted to the webview so the UI can show the 6-digit code prompt.
#[derive(Debug, Clone, Serialize)]
pub struct PairingRequestEvent {
    pub id: u64,
    pub sas: String,
    pub peer_name: String,
    pub peer_platform: String,
    pub peer_device_id: String,
}

/// Emitted for bottom-right notifications. Never contains clipboard content.
#[derive(Debug, Clone, Serialize)]
pub struct ToastEvent {
    pub kind: &'static str,
    pub message: String,
}

/// Emitted while a file offer is pending or chunks are flowing, so the UI can
/// draw a live progress bar. Carries only the display name, byte counts and
/// phase — never file contents, paths or the temporary file name.
#[derive(Debug, Clone, Serialize)]
pub struct TransferProgressEvent {
    pub peer_id: String,
    pub peer_name: String,
    /// `"send"` or `"receive"`.
    pub direction: &'static str,
    pub transfer_id: String,
    pub file_name: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// `"offering"`, `"transferring"`, `"verifying"`, `"done"`, `"failed"` or
    /// `"declined"`.
    pub phase: &'static str,
}

/// One file in the received folder, shown in Settings so people can see what
/// arrived without leaving the app.
#[derive(Debug, Clone, Serialize)]
pub struct ReceivedFileDto {
    pub name: String,
    pub size: u64,
    pub modified_at_ms: u64,
}
