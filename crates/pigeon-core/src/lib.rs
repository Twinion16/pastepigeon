//! PastePigeon core.
//!
//! Shared, platform-neutral building blocks used by the Windows app, the CLI
//! node and (through the wire protocol) the Android and iOS clients:
//!
//! * clipboard item model and validation
//! * on-device sensitive-content detection
//! * device identity, Noise XX handshakes and 6-digit SAS
//! * pairing URIs and encrypted sessions
//! * trusted device store and clipboard history
//! * loop-safe clipboard sync engine
//! * local-network discovery of trusted devices (unauthenticated hint only)
//! * chunked, integrity-checked file transfer over encrypted sessions

pub mod connection;
pub mod crypto;
pub mod discovery;
pub mod error;
pub mod history;
pub mod identity;
pub mod model;
pub mod pairing;
pub mod protocol;
pub mod sensitive;
pub mod session;
pub mod sync;
pub mod transfer;
pub mod trust;

pub use connection::{
    accept_connection, connect_to_host, connect_trusted, connect_trusted_host, now_ms,
    ActiveSession, AuthPrompt, PairingOffer,
};
pub use crypto::derive_sas;
pub use discovery::{
    AnnouncementInfo, DiscoveredPeer, DiscoveryBrowser, DiscoveryResponder, DEFAULT_DISCOVERY_PORT,
    DISCOVERY_PROBE,
};
pub use error::{Error, Result};
pub use history::{EntrySource, History, HistoryEntry, HistoryFilter, SourceFilter};
pub use identity::{Identity, Platform};
pub use model::{classify, ClipboardItem, ContentKind, MAX_TEXT_BYTES};
pub use pairing::{normalize_host, normalize_host_port, resolve_host_port, PairingUri};
pub use protocol::{AckStatus, WireMessage, PROTOCOL_VERSION};
pub use sensitive::{assess_sensitivity, SensitivityReport};
pub use session::Session;
pub use sync::{CaptureOutcome, RemoteOutcome, SensitivePolicy, SyncEngine, SyncPolicy};
pub use transfer::{
    sanitize_file_name, supported_capabilities, FileOffer, FileReceiver, OutgoingFile,
    FILE_CHUNK_BYTES, FILE_TRANSFER_CAPABILITY, MAX_FILE_BYTES,
};
pub use trust::{DevicePermissions, TrustStore, TrustedDevice};
