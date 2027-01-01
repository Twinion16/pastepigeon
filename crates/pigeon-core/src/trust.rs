use std::fs;
use std::path::Path;

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::identity::{decode_key, sanitize_name, Platform};
use crate::{Error, Result};

pub const TRUST_VERSION: u32 = 1;

/// What a trusted device is allowed to do. Clipboard sync is opt-in per device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicePermissions {
    /// Exchange clipboard items with this device.
    pub clipboard_sync: bool,
    /// Automatically place received clipboard items on the local clipboard.
    pub auto_apply: bool,
    /// May send files to this device (reserved for the transfer engine).
    pub receive_files: bool,
}

impl Default for DevicePermissions {
    fn default() -> Self {
        Self {
            clipboard_sync: true,
            auto_apply: true,
            receive_files: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    /// 32 hex chars derived from `static_public_key`.
    pub device_id: String,
    pub name: String,
    pub platform: Platform,
    /// base64url X25519 public key observed during a Noise handshake.
    pub static_public_key: String,
    pub paired_at_ms: u64,
    #[serde(default)]
    pub permissions: DevicePermissions,
}

impl TrustedDevice {
    pub fn public_bytes(&self) -> Result<[u8; 32]> {
        decode_key(&self.static_public_key, "trusted public key")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustStore {
    pub version: u32,
    #[serde(default)]
    pub devices: Vec<TrustedDevice>,
}

impl Default for TrustStore {
    fn default() -> Self {
        Self {
            version: TRUST_VERSION,
            devices: Vec::new(),
        }
    }
}

impl TrustStore {
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        let store: TrustStore = serde_json::from_str(&raw)?;
        if store.version != TRUST_VERSION {
            return Err(Error::Protocol(format!(
                "unsupported trust store version {}",
                store.version
            )));
        }
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn find_by_key(&self, public_key: &[u8; 32]) -> Option<&TrustedDevice> {
        self.devices
            .iter()
            .find(|d| d.public_bytes().map(|k| &k == public_key).unwrap_or(false))
    }

    pub fn find_by_id(&self, device_id: &str) -> Option<&TrustedDevice> {
        self.devices.iter().find(|d| d.device_id == device_id)
    }

    /// Insert or refresh a device. Existing permissions are preserved unless
    /// `reset_permissions` is set (used on re-pairing).
    pub fn upsert(
        &mut self,
        device_id: String,
        name: String,
        platform: Platform,
        public_key: [u8; 32],
        now_ms: u64,
        reset_permissions: bool,
    ) -> TrustedDevice {
        let public_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public_key);
        if let Some(existing) = self.devices.iter_mut().find(|d| d.device_id == device_id) {
            existing.name = sanitize_name(&name, "Paired device");
            existing.platform = platform;
            existing.static_public_key = public_b64;
            existing.paired_at_ms = now_ms;
            if reset_permissions {
                existing.permissions = DevicePermissions::default();
            }
            return existing.clone();
        }
        let device = TrustedDevice {
            device_id,
            name: sanitize_name(&name, "Paired device"),
            platform,
            static_public_key: public_b64,
            paired_at_ms: now_ms,
            permissions: DevicePermissions::default(),
        };
        self.devices.push(device.clone());
        device
    }

    pub fn remove(&mut self, device_id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| d.device_id != device_id);
        self.devices.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_preserves_permissions_and_remove_works() {
        let mut store = TrustStore::default();
        let d = store.upsert(
            "a".repeat(32),
            "Phone".into(),
            Platform::Android,
            [7u8; 32],
            100,
            true,
        );
        assert!(d.permissions.clipboard_sync);
        store.devices[0].permissions.auto_apply = false;
        let d2 = store.upsert(
            "a".repeat(32),
            "Renamed".into(),
            Platform::Android,
            [7u8; 32],
            200,
            false,
        );
        assert_eq!(d2.name, "Renamed");
        assert!(!d2.permissions.auto_apply);
        assert!(store.find_by_key(&[7u8; 32]).is_some());
        assert!(store.remove(&"a".repeat(32)));
        assert!(store.devices.is_empty());
    }
}
