use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::model::ClipboardItem;
use crate::{Error, Result};

pub const PROTOCOL_VERSION: &str = "pastepigeon/1";

/// Maximum size of one plaintext application message before encryption.
/// A 64 KiB text item plus JSON envelope and metadata fits comfortably.
pub const MAX_MESSAGE_BYTES: usize = 128 * 1024;
/// Maximum size of an encrypted frame on the wire (plaintext + AEAD tag).
pub const MAX_FRAME_BYTES: usize = MAX_MESSAGE_BYTES + 64;
/// Handshake frames carry no payload in Noise XX and are tiny.
pub const MAX_HANDSHAKE_FRAME_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckStatus {
    Stored,
    Duplicate,
    BlockedSensitive,
    Rejected,
}

/// Messages exchanged inside the Noise-encrypted transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireMessage {
    Hello {
        protocol: String,
        device_id: String,
        device_name: String,
        platform: String,
        pairing_token: Option<String>,
        /// Optional extension tokens (for example `file_transfer_v1`).
        /// Older peers ignore the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
    },
    HelloAck {
        protocol: String,
        device_id: String,
        device_name: String,
        platform: String,
        accepted: bool,
        pairing_required: bool,
        trusted: bool,
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
    },
    SasConfirm {
        approved: bool,
    },
    ClipboardUpdate {
        item: ClipboardItem,
    },
    ClipboardAck {
        item_id: String,
        status: AckStatus,
        reason: Option<String>,
    },
    /// File transfer extension (`file_transfer_v1`): sender offers a file.
    FileOffer {
        transfer_id: String,
        name: String,
        size: u64,
        blake3: String,
    },
    /// Receiver accepts or rejects an offer.
    FileResponse {
        transfer_id: String,
        accepted: bool,
        reason: Option<String>,
    },
    /// One ordered chunk of a file; `data` is base64 of at most 44 KiB.
    FileChunk {
        transfer_id: String,
        index: u64,
        data: String,
    },
    /// Sender signals that every byte has been sent.
    FileComplete {
        transfer_id: String,
    },
    /// Receiver reports the verified result of a transfer.
    FileResult {
        transfer_id: String,
        ok: bool,
        saved_name: Option<String>,
        reason: Option<String>,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    Goodbye {
        reason: Option<String>,
    },
}

/// Write a big-endian length-prefixed frame.
pub fn write_frame<W: Write>(writer: &mut W, body: &[u8]) -> Result<()> {
    if body.len() > MAX_FRAME_BYTES {
        return Err(Error::TooLarge(body.len(), MAX_FRAME_BYTES));
    }
    let len = (body.len() as u32).to_be_bytes();
    writer.write_all(&len)?;
    writer.write_all(body)?;
    writer.flush()?;
    Ok(())
}

/// Read a big-endian length-prefixed frame, enforcing `max_len`.
pub fn read_frame<R: Read>(reader: &mut R, max_len: usize) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Err(Error::Disconnected),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
            return Err(Error::Disconnected)
        }
        Err(e) => return Err(Error::Io(e)),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 {
        return Err(Error::Protocol("empty frame".into()));
    }
    if len > max_len {
        return Err(Error::TooLarge(len, max_len));
    }
    let mut body = vec![0u8; len];
    match reader.read_exact(&mut body) {
        Ok(()) => Ok(body),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(Error::Disconnected),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => Err(Error::Disconnected),
        Err(e) => Err(Error::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_roundtrip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"hello").unwrap();
        assert_eq!(&buf[..4], &[0, 0, 0, 5]);
        let mut cursor = std::io::Cursor::new(buf);
        assert_eq!(read_frame(&mut cursor, 1024).unwrap(), b"hello");
    }

    #[test]
    fn oversized_and_truncated_frames_are_rejected() {
        let mut cursor = std::io::Cursor::new(vec![0, 0, 1, 0, 1, 2]);
        assert!(matches!(
            read_frame(&mut cursor, 100),
            Err(Error::TooLarge(256, 100))
        ));
        let mut cursor = std::io::Cursor::new(vec![0, 0, 0, 5, 1]);
        assert!(matches!(
            read_frame(&mut cursor, 100),
            Err(Error::Disconnected)
        ));
        let mut cursor = std::io::Cursor::new(Vec::<u8>::new());
        assert!(matches!(
            read_frame(&mut cursor, 100),
            Err(Error::Disconnected)
        ));
    }

    #[test]
    fn wire_messages_roundtrip_as_tagged_json() {
        let msg = WireMessage::ClipboardAck {
            item_id: "a".repeat(32),
            status: AckStatus::Stored,
            reason: None,
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("\"type\":\"clipboard_ack\""));
        let back: WireMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, msg);
    }
}
