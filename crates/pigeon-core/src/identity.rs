use std::fs;
use std::path::Path;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::crypto::NOISE_PARAMS;
use crate::{Error, Result};

pub const IDENTITY_VERSION: u32 = 1;

/// Platform label advertised to trusted peers. Never used for authentication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Android,
    Ios,
    Macos,
    Linux,
    Web,
    Unknown,
}

impl Platform {
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Android => "android",
            Platform::Ios => "ios",
            Platform::Macos => "macos",
            Platform::Linux => "linux",
            Platform::Web => "web",
            Platform::Unknown => "unknown",
        }
    }

    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "android") {
            Platform::Android
        } else if cfg!(target_os = "ios") {
            Platform::Ios
        } else if cfg!(target_os = "macos") {
            Platform::Macos
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else {
            Platform::Unknown
        }
    }
}

/// Long-term device identity: an X25519 static key pair plus display metadata.
///
/// The private key never leaves the device. `device_id` is a 128-bit BLAKE3
/// fingerprint of the public key and is only an identifier, not a secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub version: u32,
    /// base64url (no padding) X25519 static private key.
    pub private_key: String,
    /// base64url (no padding) X25519 static public key.
    pub public_key: String,
    pub name: String,
    pub platform: Platform,
}

impl Identity {
    pub fn generate(name: impl Into<String>, platform: Platform) -> Result<Self> {
        let params = NOISE_PARAMS
            .parse()
            .map_err(|e| Error::Crypto(format!("noise params: {e:?}")))?;
        let keypair = snow::Builder::new(params)
            .generate_keypair()
            .map_err(|e| Error::Crypto(format!("keygen failed: {e:?}")))?;
        Ok(Self {
            version: IDENTITY_VERSION,
            private_key: URL_SAFE_NO_PAD.encode(keypair.private),
            public_key: URL_SAFE_NO_PAD.encode(keypair.public),
            name: sanitize_name(&name.into(), "PastePigeon device"),
            platform,
        })
    }

    pub fn private_bytes(&self) -> Result<[u8; 32]> {
        decode_key(&self.private_key, "private key")
    }

    pub fn public_bytes(&self) -> Result<[u8; 32]> {
        decode_key(&self.public_key, "public key")
    }

    /// 32 lowercase hex characters: first 16 bytes of BLAKE3(public key).
    pub fn device_id(&self) -> String {
        match self.public_bytes() {
            Ok(pubkey) => device_id_from_public(&pubkey),
            Err(_) => String::new(),
        }
    }

    pub fn set_profile(&mut self, name: impl Into<String>, platform: Platform) {
        self.name = sanitize_name(&name.into(), "PastePigeon device");
        self.platform = platform;
    }

    pub fn load_or_create(
        path: &Path,
        default_name: &str,
        default_platform: Platform,
    ) -> Result<Self> {
        if path.exists() {
            return Self::load(path);
        }
        let identity = Self::generate(default_name, default_platform)?;
        identity.save(path)?;
        Ok(identity)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)?;
        let identity: Identity = serde_json::from_str(&raw)?;
        if identity.version != IDENTITY_VERSION {
            return Err(Error::Protocol(format!(
                "unsupported identity version {}",
                identity.version
            )));
        }
        // Validate key material eagerly.
        let _ = identity.private_bytes()?;
        let _ = identity.public_bytes()?;
        Ok(identity)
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
}

pub fn device_id_from_public(public_key: &[u8; 32]) -> String {
    let hash = blake3::hash(public_key);
    hex::encode(&hash.as_bytes()[..16])
}

pub fn decode_key(value: &str, what: &str) -> Result<[u8; 32]> {
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| Error::Crypto(format!("invalid base64url {what}")))?;
    bytes
        .try_into()
        .map_err(|_| Error::Crypto(format!("{what} must be 32 bytes")))
}

pub fn sanitize_name(input: &str, fallback: &str) -> String {
    let cleaned: String = input.chars().filter(|c| !c.is_control()).take(64).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_identity_has_stable_shape() {
        let id = Identity::generate("  My Laptop\n", Platform::Windows).unwrap();
        assert_eq!(id.name, "My Laptop");
        assert_eq!(id.device_id().len(), 32);
        assert!(id.device_id().chars().all(|c| c.is_ascii_hexdigit()));
        assert!(id.device_id().chars().all(|c| !c.is_ascii_uppercase()));
        assert_eq!(id.public_bytes().unwrap().len(), 32);
    }

    #[test]
    fn identity_roundtrips_through_disk() {
        let dir = std::env::temp_dir().join(format!("pigeon-id-{}", std::process::id()));
        let _ = fs::remove_file(dir.join("identity.json"));
        let path = dir.join("identity.json");
        let id = Identity::generate("Desk PC", Platform::Windows).unwrap();
        id.save(&path).unwrap();
        let loaded = Identity::load(&path).unwrap();
        assert_eq!(id.device_id(), loaded.device_id());
        assert_eq!(id.private_bytes().unwrap(), loaded.private_bytes().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_names_fall_back() {
        assert_eq!(sanitize_name("   ", "fallback"), "fallback");
        assert_eq!(sanitize_name("a\u{0000}b", "fallback"), "ab");
    }
}
