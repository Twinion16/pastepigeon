use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};

use crate::identity::decode_key;
use crate::{Error, Result};

pub const PAIRING_URI_PREFIX: &str = "pastepigeon://pair?";
pub const PAIRING_URI_VERSION: &str = "1";

/// Validate and canonicalise a host (IP literal or DNS hostname) without a port.
///
/// Accepts IPv4 literals, bracketed or bare IPv6 literals and ASCII DNS
/// hostnames (letters, digits, hyphens; labels of 1–63 bytes; optional single
/// trailing dot). IPv6 literals are returned without brackets in their
/// canonical compressed form, DNS names are lowercased. Malformed IPv4-like
/// names (`192.168.1`, `999.1.1.1`) are rejected rather than treated as DNS
/// names, because resolving them could silently reach a different host.
pub fn normalize_host(input: &str) -> Result<String> {
    if input.is_empty() {
        return Err(Error::InvalidAddress("host is empty".into()));
    }
    if input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::InvalidAddress(
            "host must not contain whitespace".into(),
        ));
    }
    if input.starts_with('[') || input.ends_with(']') {
        let Some(inner) = input.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            return Err(Error::InvalidAddress(
                "malformed bracketed IPv6 address".into(),
            ));
        };
        let ip: Ipv6Addr = inner
            .parse()
            .map_err(|_| Error::InvalidAddress("bracketed host must be an IPv6 address".into()))?;
        return Ok(ip.to_string());
    }
    if let Ok(ip) = input.parse::<Ipv4Addr>() {
        return Ok(ip.to_string());
    }
    if input.contains(':') {
        let ip: Ipv6Addr = input
            .parse()
            .map_err(|_| Error::InvalidAddress("host is not a valid IPv6 address".into()))?;
        return Ok(ip.to_string());
    }

    let name = input.strip_suffix('.').unwrap_or(input);
    if name.is_empty() || name.len() > 253 {
        return Err(Error::InvalidAddress(
            "hostname must be 1-253 characters".into(),
        ));
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(Error::InvalidAddress(
                "hostname labels must be 1-63 characters".into(),
            ));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(Error::InvalidAddress(
                "hostname labels may only contain letters, digits and hyphens".into(),
            ));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(Error::InvalidAddress(
                "hostname labels must not start or end with a hyphen".into(),
            ));
        }
    }
    let last = name.rsplit('.').next().unwrap_or(name);
    if last.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidAddress(
            "host looks like an invalid IP address".into(),
        ));
    }
    Ok(name.to_ascii_lowercase())
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Split and validate `host:port`, returning the canonical host (unbracketed)
/// and the port.
fn parse_host_port(input: &str) -> Result<(String, u16)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidAddress("address is empty".into()));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::InvalidAddress(
            "address must not contain whitespace".into(),
        ));
    }
    let (host, port_text) = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((inside, after)) = rest.split_once(']') else {
            return Err(Error::InvalidAddress(
                "missing closing ']' in IPv6 address".into(),
            ));
        };
        let Some(port) = after.strip_prefix(':') else {
            return Err(Error::InvalidAddress(
                "address must include a port (host:port)".into(),
            ));
        };
        (normalize_host(&format!("[{inside}]"))?, port)
    } else {
        let Some((host, port)) = trimmed.rsplit_once(':') else {
            return Err(Error::InvalidAddress(
                "address must include a port (host:port)".into(),
            ));
        };
        if host.contains(':') {
            return Err(Error::InvalidAddress(
                "IPv6 addresses must be enclosed in brackets, e.g. [fd00::1]:47823".into(),
            ));
        }
        (normalize_host(host)?, port)
    };
    if port_text.is_empty() || port_text.len() > 5 || !port_text.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::InvalidAddress(
            "port must be a number between 1 and 65535".into(),
        ));
    }
    let port: u16 = port_text
        .parse()
        .map_err(|_| Error::InvalidAddress("port must be between 1 and 65535".into()))?;
    if port == 0 {
        return Err(Error::InvalidAddress(
            "port must be between 1 and 65535".into(),
        ));
    }
    Ok((host, port))
}

/// Validate and canonicalise a `host:port` dial string.
///
/// `host` may be an IPv4 literal, a bracketed IPv6 literal such as
/// `[fd00::1]:47823`, or a DNS hostname such as `my-pc.tailnet.ts.net:47823`.
/// Hostnames are lowercased and a single trailing dot is dropped.
pub fn normalize_host_port(input: &str) -> Result<String> {
    let (host, port) = parse_host_port(input)?;
    Ok(format_host_port(&host, port))
}

/// Resolve a validated `host:port` string into socket addresses, preserving
/// order and dropping duplicates. Literal IPs never touch the resolver.
pub fn resolve_host_port(host: &str) -> Result<Vec<SocketAddr>> {
    let (host, port) = parse_host_port(host)?;
    let mut addrs: Vec<SocketAddr> = Vec::new();
    if let Ok(ip) = host.parse::<IpAddr>() {
        addrs.push(SocketAddr::new(ip, port));
    } else {
        let resolved = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| Error::Resolve(format!("{host}: {e}")))?;
        for addr in resolved {
            if !addrs.contains(&addr) {
                addrs.push(addr);
            }
        }
    }
    if addrs.is_empty() {
        return Err(Error::Resolve(format!("{host}: no addresses returned")));
    }
    Ok(addrs)
}

/// Contents of a pairing QR code / link.
///
/// The one-time `token` authorises a single pairing attempt while the host's
/// pairing mode is open. `public_key` pins the host's static Noise key so the
/// joining device rejects any other server before showing the 6-digit code.
///
/// `host` is a normalized `host:port` string: a LAN IP, a VPN/Tailscale IP, or
/// a DNS hostname / DDNS name pointing at a reachable address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub host: String,
    /// base64url (no padding) 16 random bytes.
    pub token: String,
    pub name: String,
    /// base64url (no padding) X25519 static public key of the host.
    pub public_key: String,
}

impl PairingUri {
    pub fn new(host: SocketAddr, token: [u8; 16], name: &str, host_public_key: &[u8; 32]) -> Self {
        Self {
            host: host.to_string(),
            token: URL_SAFE_NO_PAD.encode(token),
            name: name.chars().filter(|c| !c.is_control()).take(64).collect(),
            public_key: URL_SAFE_NO_PAD.encode(host_public_key),
        }
    }

    pub fn to_uri(&self) -> String {
        format!(
            "{PAIRING_URI_PREFIX}v={PAIRING_URI_VERSION}&host={}&token={}&name={}&pk={}",
            utf8_percent_encode(&self.host, NON_ALPHANUMERIC),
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
        let host =
            normalize_host_port(&host.ok_or_else(|| Error::PairingUri("missing host".into()))?)
                .map_err(|_| {
                    Error::PairingUri("host must be a hostname or IP address and port".into())
                })?;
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
        assert_eq!(parsed.host, "[::1]:47823");
    }

    #[test]
    fn hostname_hosts_are_supported_and_normalized() {
        let mut uri = sample();
        uri.host = "My-PC.Tailnet.TS.NET.:47823".into();
        let parsed = PairingUri::parse(&uri.to_uri()).unwrap();
        assert_eq!(parsed.host, "my-pc.tailnet.ts.net:47823");

        let mut ipv6 = sample();
        ipv6.host = "[FD00:0000::00AB]:47823".into();
        assert_eq!(
            PairingUri::parse(&ipv6.to_uri()).unwrap().host,
            "[fd00::ab]:47823"
        );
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

    #[test]
    fn host_port_normalization_rules() {
        assert_eq!(
            normalize_host_port(" 192.168.1.5:47823 ").unwrap(),
            "192.168.1.5:47823"
        );
        assert_eq!(
            normalize_host_port("My-PC.Example.COM.:443").unwrap(),
            "my-pc.example.com:443"
        );
        assert_eq!(
            normalize_host_port("[FD00:0::1]:47823").unwrap(),
            "[fd00::1]:47823"
        );
        assert_eq!(normalize_host_port("localhost:1").unwrap(), "localhost:1");

        for bad in [
            "",
            "   ",
            "example.com",
            "example.com:0",
            "example.com:65536",
            "example.com:-1",
            "example.com:abc",
            "example.com:",
            ":47823",
            "user@example.com:47823",
            "example.com/path:47823",
            "exa mple.com:47823",
            "bad_host:47823",
            "-bad.example:47823",
            "bad-.example:47823",
            "a..b:47823",
            "example.com:47823:1",
            "fd00::1:47823",
            "[fd00::1]",
            "[::1]47823",
            "[not-v6]:47823",
            "[]:47823",
            "192.168.1:47823",
            "999.1.1.1:47823",
            "12345:47823",
            "example.123:47823",
        ] {
            assert!(
                normalize_host_port(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn host_normalization_and_resolution() {
        assert_eq!(normalize_host("LOCALHOST").unwrap(), "localhost");
        assert_eq!(normalize_host("[::1]").unwrap(), "::1");
        assert_eq!(normalize_host("127.0.0.1").unwrap(), "127.0.0.1");
        assert!(normalize_host("").is_err());
        assert!(normalize_host("a b").is_err());
        assert!(normalize_host("192.168.1").is_err());

        let literal = resolve_host_port("127.0.0.1:47823").unwrap();
        assert_eq!(
            literal,
            vec!["127.0.0.1:47823".parse::<SocketAddr>().unwrap()]
        );
        let v6 = resolve_host_port("[::1]:47823").unwrap();
        assert_eq!(v6, vec!["[::1]:47823".parse::<SocketAddr>().unwrap()]);
        assert!(resolve_host_port("127.0.0.1:0").is_err());

        let localhost = resolve_host_port("localhost:47823").unwrap();
        assert!(!localhost.is_empty());
        assert!(localhost.iter().all(|a| a.port() == 47823));
        let unique = {
            let mut v = localhost.clone();
            v.sort();
            v.dedup();
            v
        };
        assert_eq!(unique.len(), localhost.len());
    }
}
