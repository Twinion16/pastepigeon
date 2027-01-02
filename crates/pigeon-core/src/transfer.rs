//! Chunked file transfer over an established encrypted session.
//!
//! File transfer is a v1 protocol extension advertised with the
//! [`FILE_TRANSFER_CAPABILITY`] token in the `hello` / `hello_ack` messages.
//! Older peers simply do not advertise it and are never sent file messages.
//!
//! Flow (all inside the Noise-encrypted session):
//!
//! 1. sender → `file_offer { transfer_id, name, size, blake3 }`
//! 2. receiver → `file_response { transfer_id, accepted, reason }`
//! 3. sender → `file_chunk { transfer_id, index, data }` × N
//! 4. sender → `file_complete { transfer_id }`
//! 5. receiver → `file_result { transfer_id, ok, saved_name, reason }`
//!
//! The receiver never trusts the offered path: only a sanitised base name is
//! used inside its save folder. Bytes are written to a temporary `.part` file,
//! the total size and BLAKE3 digest are verified, and only then is the file
//! renamed into place (with a ` (1)`, ` (2)`, … suffix if the name is taken).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::protocol::WireMessage;
use crate::{Error, Result};

/// Capability token advertised in `hello` / `hello_ack`.
pub const FILE_TRANSFER_CAPABILITY: &str = "file_transfer_v1";
/// Protocol v1 hard cap for a single file. Receivers may enforce a lower cap.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Raw bytes carried by one `file_chunk` message. Base64 expands 44 KiB to
/// ~60 KiB, which keeps the JSON envelope comfortably below Noise's 65535-byte
/// transport message limit.
pub const FILE_CHUNK_BYTES: usize = 44 * 1024;
/// Longest file name kept by the sanitiser (Unicode scalar values).
pub const MAX_FILE_NAME_CHARS: usize = 128;

/// Metadata sent in a `file_offer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileOffer {
    /// 32 lowercase hex characters (16 random bytes chosen by the sender).
    pub transfer_id: String,
    /// Sanitised base name suggested by the sender.
    pub name: String,
    /// Exact file size in bytes.
    pub size: u64,
    /// 64 lowercase hex characters: BLAKE3 digest of the whole file.
    pub blake3: String,
}

impl FileOffer {
    pub fn to_message(&self) -> WireMessage {
        WireMessage::FileOffer {
            transfer_id: self.transfer_id.clone(),
            name: self.name.clone(),
            size: self.size,
            blake3: self.blake3.clone(),
        }
    }
}

/// Capabilities this implementation advertises after the handshake.
pub fn supported_capabilities() -> Vec<String> {
    vec![FILE_TRANSFER_CAPABILITY.to_string()]
}

fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_transfer_id(id: &str) -> bool {
    is_lower_hex(id, 32)
}

fn valid_blake3(hash: &str) -> bool {
    is_lower_hex(hash, 64)
}

fn is_reserved_windows_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (bytes.starts_with(b"COM") || bytes.starts_with(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

/// Turn an untrusted remote file name into a safe single path component.
///
/// Directories are dropped (everything before the last `/` or `\`), control
/// characters and Windows-reserved punctuation are replaced, trailing dots and
/// spaces are trimmed, Windows device names (`CON`, `NUL`, `COM1`, …) are
/// prefixed with `_`, and the result is capped at [`MAX_FILE_NAME_CHARS`].
pub fn sanitize_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let mut cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            other => other,
        })
        .collect();
    cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    // A trimmed name made only of dots/spaces (or empty) is not usable.
    if cleaned.chars().all(|c| c == '.' || c.is_whitespace()) {
        cleaned.clear();
    }
    if cleaned.is_empty() {
        return "file".to_string();
    }
    let stem = cleaned.split('.').next().unwrap_or(&cleaned).trim_end();
    if is_reserved_windows_name(stem) {
        cleaned.insert(0, '_');
    }
    if cleaned.chars().count() > MAX_FILE_NAME_CHARS {
        cleaned = cleaned.chars().take(MAX_FILE_NAME_CHARS).collect();
        cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
        if cleaned.is_empty() {
            return "file".to_string();
        }
    }
    cleaned
}

fn split_stem_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], &name[pos..]),
        _ => (name, ""),
    }
}

/// Pick a file name in `dir` that does not exist yet: `name`, then
/// `stem (1).ext`, `stem (2).ext`, …
fn unique_file_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, ext) = split_stem_ext(name);
    for index in 1..=999u32 {
        let candidate = format!("{stem} ({index}){ext}");
        if !dir.join(&candidate).exists() {
            return candidate;
        }
    }
    let mut suffix = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut suffix);
    format!("{stem}-{}{ext}", hex::encode(suffix))
}

/// A file being sent: hashes it up front and produces offer/chunk/complete
/// messages for an established session.
pub struct OutgoingFile {
    offer: FileOffer,
    reader: File,
    sent_chunks: u64,
    sent_bytes: u64,
}

impl OutgoingFile {
    /// Open a regular file, hash it and prepare an offer. Refuses anything
    /// larger than [`MAX_FILE_BYTES`] and non-regular files (directories,
    /// devices, …).
    pub fn open(path: &Path) -> Result<Self> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(Error::Protocol(
                "only regular files can be transferred".into(),
            ));
        }
        let size = metadata.len();
        if size > MAX_FILE_BYTES {
            return Err(Error::TooLarge(size as usize, MAX_FILE_BYTES as usize));
        }
        let raw_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = sanitize_file_name(&raw_name);

        let mut reader = File::open(path)?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        reader.seek(SeekFrom::Start(0))?;

        let mut id = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut id);
        let offer = FileOffer {
            transfer_id: hex::encode(id),
            name,
            size,
            blake3: hasher.finalize().to_hex().to_string(),
        };
        Ok(Self {
            offer,
            reader,
            sent_chunks: 0,
            sent_bytes: 0,
        })
    }

    pub fn offer(&self) -> &FileOffer {
        &self.offer
    }

    pub fn offer_message(&self) -> WireMessage {
        self.offer.to_message()
    }

    pub fn chunks_sent(&self) -> u64 {
        self.sent_chunks
    }

    pub fn bytes_sent(&self) -> u64 {
        self.sent_bytes
    }

    /// Next encrypted `file_chunk` message, or `None` once every byte has been
    /// read. Chunks are produced in order starting at index 0.
    pub fn next_chunk(&mut self) -> Result<Option<WireMessage>> {
        let remaining = self.offer.size - self.sent_bytes;
        if remaining == 0 {
            return Ok(None);
        }
        let want = remaining.min(FILE_CHUNK_BYTES as u64) as usize;
        let mut buffer = vec![0u8; want];
        self.reader.read_exact(&mut buffer)?;
        let data = base64::engine::general_purpose::STANDARD.encode(&buffer);
        let index = self.sent_chunks;
        self.sent_chunks += 1;
        self.sent_bytes += want as u64;
        Ok(Some(WireMessage::FileChunk {
            transfer_id: self.offer.transfer_id.clone(),
            index,
            data,
        }))
    }

    pub fn complete_message(&self) -> WireMessage {
        WireMessage::FileComplete {
            transfer_id: self.offer.transfer_id.clone(),
        }
    }
}

struct Incoming {
    transfer_id: String,
    name: String,
    size: u64,
    blake3: String,
    temp_path: PathBuf,
    file: File,
    hasher: blake3::Hasher,
    received: u64,
    next_index: u64,
}

/// Receives at most one incoming file at a time into `save_dir`.
///
/// The caller decides whether the peer is allowed to send files (for example
/// from the per-device `receive_files` permission) and passes that as
/// `allowed` to [`FileReceiver::handle_offer`].
pub struct FileReceiver {
    save_dir: PathBuf,
    max_file_bytes: u64,
    active: Option<Incoming>,
}

impl FileReceiver {
    pub fn new(save_dir: impl Into<PathBuf>) -> Self {
        Self {
            save_dir: save_dir.into(),
            max_file_bytes: MAX_FILE_BYTES,
            active: None,
        }
    }

    /// Lower (never raise) the per-file cap enforced by this receiver.
    pub fn with_max_file_bytes(mut self, max_file_bytes: u64) -> Self {
        self.max_file_bytes = max_file_bytes.min(MAX_FILE_BYTES);
        self
    }

    pub fn save_dir(&self) -> &Path {
        &self.save_dir
    }

    pub fn max_file_bytes(&self) -> u64 {
        self.max_file_bytes
    }

    pub fn active_transfer_id(&self) -> Option<&str> {
        self.active.as_ref().map(|a| a.transfer_id.as_str())
    }

    /// Snapshot of the incoming transfer currently being written, if any:
    /// `(transfer_id, sanitised file name, bytes received so far, offered size)`.
    /// Intended for progress reporting; the temporary path is never exposed.
    pub fn active_progress(&self) -> Option<(&str, &str, u64, u64)> {
        self.active.as_ref().map(|active| {
            (
                active.transfer_id.as_str(),
                active.name.as_str(),
                active.received,
                active.size,
            )
        })
    }

    /// Accept or reject an offer; returns the `file_response` to send back.
    ///
    /// All checks (permission, active transfer, size cap, malformed metadata,
    /// save-folder I/O) happen before a temporary file is created, so a
    /// rejected offer leaves no state behind.
    pub fn handle_offer(&mut self, offer: &FileOffer, allowed: bool) -> WireMessage {
        let reject = |reason: &str| WireMessage::FileResponse {
            transfer_id: offer.transfer_id.clone(),
            accepted: false,
            reason: Some(reason.to_string()),
        };
        if !valid_transfer_id(&offer.transfer_id) {
            return reject("invalid transfer id");
        }
        if !allowed {
            return reject("receiving files is disabled for this device");
        }
        if self.active.is_some() {
            return reject("another file transfer is already in progress");
        }
        if !valid_blake3(&offer.blake3) {
            return reject("invalid file hash");
        }
        if offer.size > self.max_file_bytes {
            return reject("file is larger than the receiver allows");
        }
        if let Err(error) = fs::create_dir_all(&self.save_dir) {
            eprintln!("pastepigeon: cannot create receive folder: {error}");
            return reject("cannot create the save folder");
        }
        let name = sanitize_file_name(&offer.name);
        let temp_path = self
            .save_dir
            .join(format!(".pastepigeon-{}.part", offer.transfer_id));
        let file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => file,
            Err(_) => return reject("cannot create a temporary file"),
        };
        self.active = Some(Incoming {
            transfer_id: offer.transfer_id.clone(),
            name,
            size: offer.size,
            blake3: offer.blake3.clone(),
            temp_path,
            file,
            hasher: blake3::Hasher::new(),
            received: 0,
            next_index: 0,
        });
        WireMessage::FileResponse {
            transfer_id: offer.transfer_id.clone(),
            accepted: true,
            reason: None,
        }
    }

    /// Feed one chunk. Returns `None` while the transfer is healthy, or a
    /// `file_result` with `ok: false` if the transfer was aborted (the caller
    /// must send it; the temporary file has already been removed).
    pub fn handle_chunk(
        &mut self,
        transfer_id: &str,
        index: u64,
        data: &str,
    ) -> Option<WireMessage> {
        match self.active.as_ref() {
            None => {
                return Some(Self::result(
                    transfer_id,
                    false,
                    None,
                    Some("no active transfer"),
                ));
            }
            Some(active) if active.transfer_id != transfer_id => {
                return Some(Self::result(
                    transfer_id,
                    false,
                    None,
                    Some("unknown transfer id"),
                ));
            }
            Some(_) => {}
        }

        let failure: Option<&'static str> = {
            let active = self.active.as_mut().expect("active transfer checked");
            if index != active.next_index {
                Some("unexpected chunk index")
            } else {
                match base64::engine::general_purpose::STANDARD.decode(data) {
                    Err(_) => Some("invalid chunk encoding"),
                    Ok(bytes) => {
                        if bytes.is_empty() || bytes.len() > FILE_CHUNK_BYTES {
                            Some("invalid chunk size")
                        } else if active.received + bytes.len() as u64 > active.size {
                            Some("transfer exceeds offered size")
                        } else if active.file.write_all(&bytes).is_err() {
                            Some("could not write the received file")
                        } else {
                            active.hasher.update(&bytes);
                            active.received += bytes.len() as u64;
                            active.next_index += 1;
                            None
                        }
                    }
                }
            }
        };

        failure.map(|reason| self.abort_active(reason))
    }

    /// Finish the active transfer: verify size and BLAKE3, then move the
    /// temporary file into the save folder. Returns the `file_result` to send
    /// and, on success, the final path on disk.
    pub fn handle_complete(&mut self, transfer_id: &str) -> (WireMessage, Option<PathBuf>) {
        let matches = self
            .active
            .as_ref()
            .map(|active| active.transfer_id == transfer_id)
            .unwrap_or(false);
        if !matches {
            return (
                Self::result(transfer_id, false, None, Some("no active transfer")),
                None,
            );
        }
        let active = self.active.take().expect("active transfer checked");
        if active.received != active.size {
            let _ = fs::remove_file(&active.temp_path);
            return (
                Self::result(
                    transfer_id,
                    false,
                    None,
                    Some("incomplete file: size does not match the offer"),
                ),
                None,
            );
        }
        let digest = active.hasher.finalize().to_hex().to_string();
        if digest != active.blake3 {
            let _ = fs::remove_file(&active.temp_path);
            return (
                Self::result(transfer_id, false, None, Some("integrity check failed")),
                None,
            );
        }
        drop(active.file);
        let final_name = unique_file_name(&self.save_dir, &active.name);
        let final_path = self.save_dir.join(&final_name);
        if fs::rename(&active.temp_path, &final_path).is_err() {
            let _ = fs::remove_file(&active.temp_path);
            return (
                Self::result(
                    transfer_id,
                    false,
                    None,
                    Some("could not move the file into the save folder"),
                ),
                None,
            );
        }
        (
            Self::result(transfer_id, true, Some(final_name.as_str()), None),
            Some(final_path),
        )
    }

    /// Forget an in-progress transfer and delete its temporary file (for
    /// example when the peer disconnects mid-transfer).
    pub fn cancel_active(&mut self) {
        if let Some(active) = self.active.take() {
            drop(active.file);
            let _ = fs::remove_file(&active.temp_path);
        }
    }

    fn abort_active(&mut self, reason: &str) -> WireMessage {
        let Some(active) = self.active.take() else {
            return Self::result("", false, None, Some(reason));
        };
        drop(active.file);
        let _ = fs::remove_file(&active.temp_path);
        Self::result(&active.transfer_id, false, None, Some(reason))
    }

    fn result(
        transfer_id: &str,
        ok: bool,
        saved_name: Option<&str>,
        reason: Option<&str>,
    ) -> WireMessage {
        WireMessage::FileResult {
            transfer_id: transfer_id.to_string(),
            ok,
            saved_name: saved_name.map(str::to_string),
            reason: reason.map(str::to_string),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let mut suffix = [0u8; 6];
        rand::thread_rng().fill_bytes(&mut suffix);
        let dir = std::env::temp_dir().join(format!(
            "pigeon-transfer-{label}-{}-{}",
            std::process::id(),
            hex::encode(suffix)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn offer_from(outgoing: &OutgoingFile) -> FileOffer {
        outgoing.offer().clone()
    }

    /// Drive a full transfer through the public sender/receiver API.
    fn run_transfer(
        outgoing: &mut OutgoingFile,
        receiver: &mut FileReceiver,
        allowed: bool,
    ) -> (WireMessage, Option<PathBuf>) {
        let offer = offer_from(outgoing);
        let response = receiver.handle_offer(&offer, allowed);
        let WireMessage::FileResponse { accepted, .. } = response else {
            panic!("expected file_response");
        };
        assert!(accepted, "offer was rejected: {response:?}");
        while let Some(chunk) = outgoing.next_chunk().unwrap() {
            let WireMessage::FileChunk {
                transfer_id,
                index,
                data,
            } = chunk
            else {
                panic!("expected file_chunk");
            };
            assert!(receiver.handle_chunk(&transfer_id, index, &data).is_none());
        }
        receiver.handle_complete(outgoing.offer().transfer_id.as_str())
    }

    #[test]
    fn sanitize_strips_paths_controls_and_reserved_names() {
        assert_eq!(sanitize_file_name("report.pdf"), "report.pdf");
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_file_name(r"C:\Users\me\AppData\secret.txt"),
            "secret.txt"
        );
        assert_eq!(
            sanitize_file_name("a<b>c:d\"e|f?g*h.txt"),
            "a_b_c_d_e_f_g_h.txt"
        );
        assert_eq!(sanitize_file_name("notes.txt...  "), "notes.txt");
        assert_eq!(sanitize_file_name(".."), "file");
        assert_eq!(sanitize_file_name(""), "file");
        assert_eq!(sanitize_file_name("CON"), "_CON");
        assert_eq!(sanitize_file_name("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_file_name("COM1"), "_COM1");
        assert_eq!(sanitize_file_name("com10.txt"), "com10.txt");
        let long = "x".repeat(300);
        assert_eq!(
            sanitize_file_name(&long).chars().count(),
            MAX_FILE_NAME_CHARS
        );
        assert_eq!(sanitize_file_name("tab\there\nname.txt"), "tabherename.txt");
    }

    #[test]
    fn roundtrip_multichunk_file_with_collision_rename() {
        let root = temp_dir("roundtrip");
        let source_dir = root.join("src");
        let save_dir = root.join("saved");
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("photo.bin");
        // Two full chunks plus a partial third chunk.
        let data: Vec<u8> = (0..(FILE_CHUNK_BYTES * 2 + 12345))
            .map(|i| (i % 251) as u8)
            .collect();
        fs::write(&source, &data).unwrap();

        let mut outgoing = OutgoingFile::open(&source).unwrap();
        assert_eq!(outgoing.offer().name, "photo.bin");
        assert_eq!(outgoing.offer().size, data.len() as u64);
        assert_eq!(outgoing.offer().blake3.len(), 64);
        let mut receiver = FileReceiver::new(&save_dir);

        let (result, saved) = run_transfer(&mut outgoing, &mut receiver, true);
        assert_eq!(outgoing.chunks_sent(), 3);
        let WireMessage::FileResult {
            ok,
            saved_name,
            reason,
            ..
        } = result
        else {
            panic!("expected file_result");
        };
        assert!(ok, "transfer failed: {reason:?}");
        assert_eq!(saved_name.as_deref(), Some("photo.bin"));
        let saved = saved.unwrap();
        assert_eq!(saved, save_dir.join("photo.bin"));
        assert_eq!(fs::read(&saved).unwrap(), data);
        assert!(receiver.active_transfer_id().is_none());
        // No temporary part files are left behind.
        let leftovers: Vec<_> = fs::read_dir(&save_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // Sending a file with the same name again keeps both copies.
        let mut second = OutgoingFile::open(&source).unwrap();
        let (result, saved) = run_transfer(&mut second, &mut receiver, true);
        let WireMessage::FileResult { ok, saved_name, .. } = result else {
            panic!("expected file_result");
        };
        assert!(ok);
        assert_eq!(saved_name.as_deref(), Some("photo (1).bin"));
        assert_eq!(fs::read(saved.unwrap()).unwrap(), data);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zero_byte_file_needs_no_chunks() {
        let root = temp_dir("empty");
        let source = root.join("empty.txt");
        fs::write(&source, b"").unwrap();
        let save_dir = root.join("saved");
        let mut outgoing = OutgoingFile::open(&source).unwrap();
        assert!(outgoing.next_chunk().unwrap().is_none());
        let mut receiver = FileReceiver::new(&save_dir);
        let (result, saved) = run_transfer(&mut outgoing, &mut receiver, true);
        let WireMessage::FileResult { ok, .. } = result else {
            panic!("expected file_result");
        };
        assert!(ok);
        assert_eq!(fs::read(saved.unwrap()).unwrap(), b"");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn active_progress_tracks_received_bytes_and_clears_after_completion() {
        let root = temp_dir("progress");
        let source = root.join("clip name.bin");
        let data: Vec<u8> = (0..(FILE_CHUNK_BYTES + 500))
            .map(|i| (i % 251) as u8)
            .collect();
        fs::write(&source, &data).unwrap();
        let mut outgoing = OutgoingFile::open(&source).unwrap();
        let mut receiver = FileReceiver::new(root.join("saved"));
        assert!(receiver.active_progress().is_none());

        let offer = offer_from(&outgoing);
        assert!(matches!(
            receiver.handle_offer(&offer, true),
            WireMessage::FileResponse { accepted: true, .. }
        ));
        let (id, name, received, size) = receiver
            .active_progress()
            .map(|(id, name, received, size)| (id.to_string(), name.to_string(), received, size))
            .unwrap();
        assert_eq!(id, offer.transfer_id);
        assert_eq!(name, "clip name.bin");
        assert_eq!((received, size), (0, data.len() as u64));

        // A second offer is rejected while one is active, leaving the
        // snapshot untouched.
        let busy = FileOffer {
            transfer_id: "1".repeat(32),
            ..offer.clone()
        };
        assert!(matches!(
            receiver.handle_offer(&busy, true),
            WireMessage::FileResponse {
                accepted: false,
                ..
            }
        ));
        assert_eq!(receiver.active_progress().unwrap().0, id);

        let full = FILE_CHUNK_BYTES as u64;
        let mut saw_first_chunk = false;
        while let Some(chunk) = outgoing.next_chunk().unwrap() {
            let WireMessage::FileChunk {
                transfer_id,
                index,
                data: encoded,
            } = chunk
            else {
                panic!("expected file_chunk");
            };
            assert!(receiver
                .handle_chunk(&transfer_id, index, &encoded)
                .is_none());
            let (_, _, received, size) = receiver.active_progress().unwrap();
            assert_eq!(received, outgoing.bytes_sent());
            assert_eq!(size, data.len() as u64);
            if !saw_first_chunk {
                assert_eq!(received, full);
                saw_first_chunk = true;
            }
        }
        assert_eq!(receiver.active_progress().unwrap().2, data.len() as u64);

        // Completion consumes the active transfer and clears the snapshot.
        let (result, saved) = receiver.handle_complete(&offer.transfer_id);
        assert!(matches!(result, WireMessage::FileResult { ok: true, .. }));
        assert!(saved.is_some());
        assert!(receiver.active_progress().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn offer_is_rejected_without_permission_or_when_too_large() {
        let root = temp_dir("reject");
        let source = root.join("doc.txt");
        fs::write(&source, b"hello world").unwrap();
        let outgoing = OutgoingFile::open(&source).unwrap();
        let mut receiver = FileReceiver::new(root.join("saved")).with_max_file_bytes(4);

        let response = receiver.handle_offer(outgoing.offer(), true);
        assert!(matches!(
            response,
            WireMessage::FileResponse {
                accepted: false,
                ..
            }
        ));
        assert!(receiver.active_transfer_id().is_none());

        let mut receiver = FileReceiver::new(root.join("saved"));
        let response = receiver.handle_offer(outgoing.offer(), false);
        match response {
            WireMessage::FileResponse {
                accepted, reason, ..
            } => {
                assert!(!accepted);
                assert!(reason.unwrap().contains("disabled"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!root.join("saved").join("doc.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tampered_content_fails_integrity_and_removes_temp_file() {
        let root = temp_dir("tamper");
        let source = root.join("doc.txt");
        fs::write(&source, b"the original bytes").unwrap();
        let save_dir = root.join("saved");
        let mut outgoing = OutgoingFile::open(&source).unwrap();
        let mut receiver = FileReceiver::new(&save_dir);
        let response = receiver.handle_offer(outgoing.offer(), true);
        assert!(matches!(
            response,
            WireMessage::FileResponse { accepted: true, .. }
        ));
        let WireMessage::FileChunk {
            transfer_id, index, ..
        } = outgoing.next_chunk().unwrap().unwrap()
        else {
            panic!("expected chunk");
        };
        let forged = base64::engine::general_purpose::STANDARD.encode(b"the tampered bytes");
        assert!(receiver
            .handle_chunk(&transfer_id, index, &forged)
            .is_none());
        let (result, saved) = receiver.handle_complete(&transfer_id);
        assert!(saved.is_none());
        match result {
            WireMessage::FileResult { ok, reason, .. } => {
                assert!(!ok);
                assert!(reason.unwrap().contains("integrity"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!save_dir.join("doc.txt").exists());
        assert_eq!(fs::read_dir(&save_dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protocol_violations_abort_and_clean_up() {
        let root = temp_dir("violations");
        let source = root.join("doc.txt");
        fs::write(&source, vec![7u8; FILE_CHUNK_BYTES + 10]).unwrap();
        let save_dir = root.join("saved");

        // Wrong chunk index aborts the transfer.
        let mut receiver = FileReceiver::new(&save_dir);
        let outgoing = OutgoingFile::open(&source).unwrap();
        let id = outgoing.offer().transfer_id.clone();
        assert!(matches!(
            receiver.handle_offer(outgoing.offer(), true),
            WireMessage::FileResponse { accepted: true, .. }
        ));
        let chunk = base64::engine::general_purpose::STANDARD.encode([1u8; 8]);
        let abort = receiver.handle_chunk(&id, 1, &chunk).unwrap();
        match abort {
            WireMessage::FileResult { ok, reason, .. } => {
                assert!(!ok);
                assert!(reason.unwrap().contains("index"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(receiver.active_transfer_id().is_none());
        assert_eq!(fs::read_dir(&save_dir).unwrap().count(), 0);

        // Invalid base64 aborts the transfer.
        let mut receiver = FileReceiver::new(&save_dir);
        let outgoing = OutgoingFile::open(&source).unwrap();
        assert!(matches!(
            receiver.handle_offer(outgoing.offer(), true),
            WireMessage::FileResponse { accepted: true, .. }
        ));
        let abort = receiver
            .handle_chunk(&outgoing.offer().transfer_id, 0, "***not-base64***")
            .unwrap();
        assert!(matches!(abort, WireMessage::FileResult { ok: false, .. }));
        assert!(receiver.active_transfer_id().is_none());

        // More bytes than offered aborts the transfer.
        let mut receiver = FileReceiver::new(&save_dir);
        let small = root.join("small.txt");
        fs::write(&small, b"abc").unwrap();
        let outgoing = OutgoingFile::open(&small).unwrap();
        assert!(matches!(
            receiver.handle_offer(outgoing.offer(), true),
            WireMessage::FileResponse { accepted: true, .. }
        ));
        let too_much = base64::engine::general_purpose::STANDARD.encode(b"abcd");
        let abort = receiver
            .handle_chunk(&outgoing.offer().transfer_id, 0, &too_much)
            .unwrap();
        assert!(matches!(abort, WireMessage::FileResult { ok: false, .. }));
        assert_eq!(fs::read_dir(&save_dir).unwrap().count(), 0);

        // Completing early is rejected and cleans up.
        let mut receiver = FileReceiver::new(&save_dir);
        let outgoing = OutgoingFile::open(&source).unwrap();
        let id = outgoing.offer().transfer_id.clone();
        assert!(matches!(
            receiver.handle_offer(outgoing.offer(), true),
            WireMessage::FileResponse { accepted: true, .. }
        ));
        let (result, saved) = receiver.handle_complete(&id);
        assert!(saved.is_none());
        assert!(matches!(result, WireMessage::FileResult { ok: false, .. }));
        assert_eq!(fs::read_dir(&save_dir).unwrap().count(), 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn second_offer_while_active_is_rejected_and_cancel_cleans_up() {
        let root = temp_dir("busy");
        let one = root.join("one.txt");
        let two = root.join("two.txt");
        fs::write(&one, b"one").unwrap();
        fs::write(&two, b"two").unwrap();
        let save_dir = root.join("saved");
        let mut receiver = FileReceiver::new(&save_dir);
        let first = OutgoingFile::open(&one).unwrap();
        let second = OutgoingFile::open(&two).unwrap();
        assert!(matches!(
            receiver.handle_offer(first.offer(), true),
            WireMessage::FileResponse { accepted: true, .. }
        ));
        match receiver.handle_offer(second.offer(), true) {
            WireMessage::FileResponse {
                accepted, reason, ..
            } => {
                assert!(!accepted);
                assert!(reason.unwrap().contains("in progress"));
            }
            other => panic!("unexpected {other:?}"),
        }
        receiver.cancel_active();
        assert!(receiver.active_transfer_id().is_none());
        assert_eq!(fs::read_dir(&save_dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn file_offer_message_roundtrips_as_tagged_json() {
        let offer = FileOffer {
            transfer_id: "a".repeat(32),
            name: "notes.txt".into(),
            size: 12,
            blake3: "b".repeat(64),
        };
        let message = offer.to_message();
        let json = serde_json::to_string(&message).unwrap();
        assert!(json.contains("\"type\":\"file_offer\""));
        let back: WireMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, message);
    }
}
