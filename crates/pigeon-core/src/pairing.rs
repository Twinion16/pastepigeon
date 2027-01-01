use std::net::SocketAddr;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};

use crate::identity::decode_key;
use crate::{Error, Result};

pub const PAIRING_URI_PREFIX: &str = "pastepigeon://pair?";
pub const PAIRING_URI_VERSION: &str = "1";

/// Contents of a pairing QR code / link.
///
/// The one-time `token` authorises a single pairing attempt while the host's
/// pairing mode is open. `public_key` pins the host's static Noise key so the
/// joining device rejects any other server before showing the 6-digit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub host: SocketAddr,
    /// base64url (no padding) 16 random bytes.
    pub token: String,
    pub name: String,
    /// base64url (no padding) X25519 static public key of the host.
    pub public_key: String,
}

impl PairingUri {
    pub fn new(host: SocketAddr, token: [u8; 16], name: &str, host_public_key: &[u8; 32]) -> Self {
        Self {
            host,
            token: URL_SAFE_NO_PAD.encode(token),
            name: name.chars().filter(|c| !c.is_control()).take(64).collect(),
            public_key: URL_SAFE_NO_PAD.encode(host_public_key),
        }
    }

    pub fn to_uri(&self) -> String {
        format!(
            "{PAIRING_URI_PREFIX}v={PAIRING_URI_VERSION}&host={}&token={}&name={}&pk={}",
            utf8_percent_encode(&self.host.to_string(), NON_ALPHANUMERIC),
            utf8_percent_encode(&self.token, NON_ALPHANUMERIC),
            utf8_percent_encode(&self.name, NON_ALPHANUMERIC),
            utf8_percent_encode(&self.public_key, NON_ALPHANUMERIC),
        )
    }

    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        let rest = trimmed
            .strip_prefix(PAIRING_URI_PREFIX)
            .ok_or_else(|| Error::PairingUri("link must start with pastepigeon://pair?".into()))?;
        if rest.is_empty() || rest.len() > 2048 {
            return Err(Error::PairingUri("link has an invalid length".into()));
        }

        let mut version = None;
        let mut host = None;
        let mut token = None;
        let mut name: Option<String> = None;
        let mut public_key = None;

        for pair in rest.split('&') {
            let (raw_key, raw_value) = pair
                .split_once('=')
                .ok_or_else(|| Error::PairingUri("malformed query parameter".into()))?;
            let value = percent_decode_str(raw_value)
                .decode_utf8()
                .map_err(|_| Error::PairingUri("query parameter is not UTF-8".into()))?
                .into_owned();
            let slot_taken = match raw_key {
                "v" => version.replace(value).is_some(),
                "host" => host.replace(value).is_some(),
                "token" => token.replace(value).is_some(),
                "name" => {
                    if name.is_some() {
                        true
                    } else {
                        name = Some(value);
                        false
                    }
                }
                "pk" => public_key.replace(value).is_some(),
                // Unknown parameters are ignored for forward compatibility.
                _ => false,
            };
            if slot_taken {
                return Err(Error::PairingUri("duplicate query parameter".into()));
            }
        }

        let version = version.ok_or_else(|| Error::PairingUri("missing v".into()))?;
        if version != PAIRING_URI_VERSION {
            return Err(Error::PairingUri(format!(
                "unsupported pairing link version {version}"
            )));
        }
        let host: SocketAddr = host
            .ok_or_else(|| Error::PairingUri("missing host".into()))?
            .parse()
            .map_err(|_| Error::PairingUri("host must be an IP address and port".into()))?;
        let token = token.ok_or_else(|| Error::PairingUri("missing token".into()))?;
        let token_bytes = URL_SAFE_NO_PAD
            .decode(&token)
            .map_err(|_| Error::PairingUri("token is not base64url".into()))?;
        if token_bytes.len() != 16 {
            return Err(Error::PairingUri("token must be 16 bytes".into()));
        }
        let public_key = public_key.ok_or_else(|| Error::PairingUri("missing pk".into()))?;
        decode_key(&public_key, "host public key")
            .map_err(|_| Error::PairingUri("pk is not a 32-byte base64url key".into()))?;

        let name = name
            .unwrap_or_else(|| "PastePigeon host".into())
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect::<String>()
            .trim()
            .to_string();

        Ok(Self {
            host,
            token,
            name: if name.is_empty() {
                "PastePigeon host".into()
            } else {
                name
            },
            public_key,
        })
    }

    pub fn token_bytes(&self) -> Result<[u8; 16]> {
        let bytes = URL_SAFE_NO_PAD
            .decode(&self.token)
            .map_err(|_| Error::PairingUri("bad token".into()))?;
        bytes
            .try_into()
            .map_err(|_| Error::PairingUri("bad token length".into()))
    }

    pub fn public_bytes(&self) -> Result<[u8; 32]> {
        decode_key(&self.public_key, "host public key")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PairingUri {
        PairingUri::new(
            "192.168.1.20:47823".parse().unwrap(),
            [9u8; 16],
            "Arav's & PC",
            &[3u8; 32],
        )
    }

    #[test]
    fn uri_roundtrips() {
        let uri = sample();
        let text = uri.to_uri();
        assert!(text.starts_with("pastepigeon://pair?v=1&"));
        let parsed = PairingUri::parse(&text).unwrap();
        assert_eq!(parsed, uri);
        assert_eq!(parsed.token_bytes().unwrap(), [9u8; 16]);
        assert_eq!(parsed.public_bytes().unwrap(), [3u8; 32]);
    }

    #[test]
    fn ipv6_host_is_supported() {
        let uri = PairingUri::new(
            "[::1]:47823".parse().unwrap(),
            [1u8; 16],
            "Local",
            &[2u8; 32],
        );
        let parsed = PairingUri::parse(&uri.to_uri()).unwrap();
        assert_eq!(parsed.host, "[::1]:47823".parse::<SocketAddr>().unwrap());
    }

    #[test]
    fn malformed_links_are_rejected() {
        assert!(PairingUri::parse("https://example.com").is_err());
        assert!(PairingUri::parse("pastepigeon://pair?v=2&host=1.2.3.4:1&token=AAAAAAAAAAAAAAAAAAAAAA&pk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
        let u = sample().to_uri();
        assert!(PairingUri::parse(&u.replace("v=1", "v=9")).is_err());
        assert!(PairingUri::parse(&u.replace("v=1&", "v=1&v=1&")).is_err());
        assert!(PairingUri::parse("pastepigeon://pair?v=1&host=not-an-address&token=AAAAAAAAAAAAAAAAAAAAAA&pk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
    }
}
