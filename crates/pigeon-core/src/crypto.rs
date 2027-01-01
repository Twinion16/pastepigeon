use std::net::TcpStream;

use snow::{HandshakeState, TransportState};

use crate::identity::Identity;
use crate::protocol::{read_frame, write_frame, MAX_HANDSHAKE_FRAME_BYTES};
use crate::{Error, Result};

pub const NOISE_PARAMS: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
/// Domain-separated Noise prologue for protocol v1.
pub const NOISE_PROLOGUE: &[u8] = b"PastePigeon/1 pairwise channel";

/// Successful Noise XX handshake with the peer's authenticated static key.
pub struct Established {
    pub transport: TransportState,
    pub remote_static: [u8; 32],
    pub handshake_hash: [u8; 32],
    pub sas: String,
}

/// Derive the 6-digit short authentication string from the Noise handshake hash.
///
/// Both devices display this code during first-time pairing and the user
/// approves only if the codes match. Because the handshake hash covers the
/// prologue and every handshake message (both static keys and ephemerals), a
/// man-in-the-middle on the network produces different codes on each side.
pub fn derive_sas(handshake_hash: &[u8]) -> String {
    let digest = blake3::derive_key("PastePigeon SAS v1", handshake_hash);
    let value = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{value:06}")
}

fn noise_params() -> Result<snow::params::NoiseParams> {
    NOISE_PARAMS
        .parse()
        .map_err(|e| Error::Crypto(format!("invalid noise params: {e:?}")))
}

/// Run the initiator side of a Noise XX handshake: write `e`, read `e, ee, s, es`,
/// write `s, se`. When `expected_remote` is set (pairing link from a QR code),
/// the responder's static key must match it.
pub fn initiator_handshake(
    stream: &mut TcpStream,
    identity: &Identity,
    expected_remote: Option<&[u8; 32]>,
) -> Result<Established> {
    let params = noise_params()?;
    let private = identity.private_bytes()?;
    let builder = snow::Builder::new(params)
        .local_private_key(&private)
        .prologue(NOISE_PROLOGUE);
    let mut hs = builder.build_initiator()?;
    let mut buf = vec![0u8; 1024];

    // -> e
    let n = hs.write_message(&[], &mut buf)?;
    write_frame(stream, &buf[..n])?;

    // <- e, ee, s, es
    let frame = read_frame(stream, MAX_HANDSHAKE_FRAME_BYTES)?;
    let n = hs.read_message(&frame, &mut buf)?;
    if n != 0 {
        return Err(Error::Protocol("unexpected payload in handshake".into()));
    }

    let remote_slice = hs
        .get_remote_static()
        .ok_or_else(|| Error::Crypto("responder did not present a static key".into()))?;
    let remote_static: [u8; 32] = remote_slice
        .try_into()
        .map_err(|_| Error::Crypto("unexpected static key length".into()))?;
    if let Some(expected) = expected_remote {
        if &remote_static != expected {
            return Err(Error::Crypto(
                "host identity key does not match the pairing link".into(),
            ));
        }
    }

    // -> s, se
    let n = hs.write_message(&[], &mut buf)?;
    write_frame(stream, &buf[..n])?;

    finish(hs, remote_static)
}

/// Run the responder side of a Noise XX handshake: read `e`, write `e, ee, s, es`,
/// read `s, se`.
pub fn responder_handshake(stream: &mut TcpStream, identity: &Identity) -> Result<Established> {
    let params = noise_params()?;
    let private = identity.private_bytes()?;
    let builder = snow::Builder::new(params)
        .local_private_key(&private)
        .prologue(NOISE_PROLOGUE);
    let mut hs = builder.build_responder()?;
    let mut buf = vec![0u8; 1024];

    // <- e
    let frame = read_frame(stream, MAX_HANDSHAKE_FRAME_BYTES)?;
    let n = hs.read_message(&frame, &mut buf)?;
    if n != 0 {
        return Err(Error::Protocol("unexpected payload in handshake".into()));
    }

    // -> e, ee, s, es
    let n = hs.write_message(&[], &mut buf)?;
    write_frame(stream, &buf[..n])?;

    // <- s, se
    let frame = read_frame(stream, MAX_HANDSHAKE_FRAME_BYTES)?;
    let n = hs.read_message(&frame, &mut buf)?;
    if n != 0 {
        return Err(Error::Protocol("unexpected payload in handshake".into()));
    }

    let remote_slice = hs
        .get_remote_static()
        .ok_or_else(|| Error::Crypto("initiator did not present a static key".into()))?;
    let remote_static: [u8; 32] = remote_slice
        .try_into()
        .map_err(|_| Error::Crypto("unexpected static key length".into()))?;

    finish(hs, remote_static)
}

fn finish(hs: HandshakeState, remote_static: [u8; 32]) -> Result<Established> {
    let hash = hs.get_handshake_hash();
    let handshake_hash: [u8; 32] = hash
        .try_into()
        .map_err(|_| Error::Crypto("unexpected handshake hash length".into()))?;
    let sas = derive_sas(&handshake_hash);
    let transport = hs.into_transport_mode()?;
    Ok(Established {
        transport,
        remote_static,
        handshake_hash,
        sas,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sas_is_stable_six_digits() {
        let a = derive_sas(&[1u8; 32]);
        let b = derive_sas(&[1u8; 32]);
        let c = derive_sas(&[2u8; 32]);
        assert_eq!(a, b);
        assert_eq!(a.len(), 6);
        assert!(a.chars().all(|ch| ch.is_ascii_digit()));
        assert_ne!(a, c);
    }

    // Full handshake tests live in connection.rs (they need real TCP sockets).
}
