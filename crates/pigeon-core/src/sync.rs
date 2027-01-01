//! Loop-safe clipboard sync engine.
//!
//! The engine decides what happens to clipboard text observed locally and to
//! clipboard items received from a trusted peer. It deliberately contains no
//! OS code so Windows, Android and iOS clients share identical policy.
//!
//! Echo-loop prevention relies on two facts:
//! 1. When a remote item is applied to the local clipboard, its content hash is
//!    remembered as the current clipboard hash. The resulting OS clipboard
//!    notification (same text) is classified as `Unchanged` and not sent back.
//! 2. When the local user copies something new, it differs from the current
//!    clipboard hash and is captured normally.

use serde::{Deserialize, Serialize};

use crate::connection::now_ms as current_time_ms;
use crate::history::{EntrySource, History};
use crate::identity::Identity;
use crate::model::{content_hash, ClipboardItem, MAX_TEXT_BYTES};
use crate::sensitive::assess_sensitivity;
use crate::Result;

/// Default number of local-origin copies that are still considered for relay-free
/// duplicate suppression. Kept small: history itself is the long-term store.
pub const DEFAULT_DEDUPE_WINDOW: usize = 32;

/// What to do when locally observed clipboard text trips a sensitivity check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SensitivePolicy {
    /// Do not store or sync flagged content (default).
    #[default]
    Block,
    /// Store and sync flagged content. Only use when the user explicitly opted in.
    Allow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPolicy {
    pub sensitive: SensitivePolicy,
    /// Maximum history entries kept on this device.
    pub max_history_entries: usize,
    /// Drop unpinned/unfavourite history older than this (milliseconds).
    pub retention_ms: Option<u64>,
}

impl Default for SyncPolicy {
    fn default() -> Self {
        Self {
            sensitive: SensitivePolicy::Block,
            max_history_entries: crate::history::DEFAULT_MAX_ENTRIES,
            retention_ms: None,
        }
    }
}

/// Result of feeding locally observed clipboard text into the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    /// Clipboard was empty/whitespace-only? No: truly empty text. Nothing stored.
    Empty,
    /// Text exceeds the protocol limit (64 KiB). Nothing stored.
    TooLarge { bytes: usize },
    /// Same content as the current known clipboard state (no change).
    Unchanged,
    /// Sensitive content blocked by policy; never stored, never synced.
    BlockedSensitive { reasons: Vec<&'static str> },
    /// A new local item was stored and should be sent to trusted peers.
    Stored { item: ClipboardItem },
}

impl CaptureOutcome {
    /// The item to broadcast, if any.
    pub fn item(&self) -> Option<&ClipboardItem> {
        match self {
            CaptureOutcome::Stored { item } => Some(item),
            _ => None,
        }
    }
}

/// Result of validating and storing an item received from a trusted peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteOutcome {
    /// Accepted and added to history; caller may apply it to the local
    /// clipboard when the peer's `auto_apply` permission is on.
    Stored { item: ClipboardItem },
    /// Already known (same id, same content as the latest entry, or identical
    /// to the current local clipboard). Acknowledge as duplicate.
    Duplicate,
    /// Flagged sensitive content blocked by local receive policy.
    BlockedSensitive { reasons: Vec<&'static str> },
    /// Structurally invalid or spoofed item.
    Rejected { reason: String },
}

impl RemoteOutcome {
    pub fn ack_reason(&self) -> Option<String> {
        match self {
            RemoteOutcome::Rejected { reason } => Some(reason.clone()),
            RemoteOutcome::BlockedSensitive { reasons } => Some(reasons.join(",")),
            _ => None,
        }
    }
}

/// Shared, deterministic clipboard sync state machine.
#[derive(Debug, Clone)]
pub struct SyncEngine {
    device_id: String,
    device_name: String,
    history: History,
    policy: SyncPolicy,
    /// Content hash of what we believe is currently on the local clipboard.
    current_clipboard_hash: Option<String>,
    /// Content hash of the most recent local item broadcast (dedupe for
    /// repeated OS change notifications).
    last_local_capture_hash: Option<String>,
}

impl SyncEngine {
    pub fn new(
        device_id: impl Into<String>,
        device_name: impl Into<String>,
        history: History,
        policy: SyncPolicy,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            device_name: device_name.into(),
            history,
            policy,
            current_clipboard_hash: None,
            last_local_capture_hash: None,
        }
    }

    pub fn from_identity(identity: &Identity, history: History, policy: SyncPolicy) -> Self {
        Self::new(identity.device_id(), identity.name.clone(), history, policy)
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Update the display name stamped on newly captured items.
    pub fn set_device_name(&mut self, name: impl Into<String>) {
        self.device_name = name.into();
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }

    pub fn policy(&self) -> &SyncPolicy {
        &self.policy
    }

    pub fn set_policy(&mut self, policy: SyncPolicy) {
        self.policy = policy;
        self.history
            .set_max_entries(self.policy.max_history_entries);
        if let Some(retention) = self.policy.retention_ms {
            self.history.enforce_retention(current_time_ms(), retention);
        }
    }

    pub fn sensitive_policy(&self) -> SensitivePolicy {
        self.policy.sensitive
    }

    pub fn set_sensitive_policy(&mut self, sensitive: SensitivePolicy) {
        self.policy.sensitive = sensitive;
    }

    /// Tell the engine what is currently on the clipboard (e.g. at startup)
    /// without broadcasting it.
    pub fn prime_clipboard(&mut self, text: Option<&str>) {
        self.current_clipboard_hash = text.filter(|t| !t.is_empty()).map(content_hash);
    }

    /// Observe clipboard text captured locally (Windows clipboard event,
    /// Android "Send copied item", etc.). A `Stored` outcome should be sent to
    /// every trusted peer with `clipboard_sync` enabled.
    pub fn capture_local(&mut self, text: &str, now_ms: u64) -> CaptureOutcome {
        if text.is_empty() {
            return CaptureOutcome::Empty;
        }
        if text.len() > MAX_TEXT_BYTES {
            return CaptureOutcome::TooLarge { bytes: text.len() };
        }
        let hash = content_hash(text);

        // Remote-applied content (or any repeated notification for the same
        // clipboard contents) never loops back to peers.
        if self.current_clipboard_hash.as_deref() == Some(hash.as_str()) {
            return CaptureOutcome::Unchanged;
        }
        if self.last_local_capture_hash.as_deref() == Some(hash.as_str())
            && self.current_clipboard_hash.is_none()
        {
            return CaptureOutcome::Unchanged;
        }

        // Record the new clipboard state even if we refuse to sync it, so a
        // later duplicate notification is treated as unchanged.
        self.current_clipboard_hash = Some(hash.clone());

        if self.policy.sensitive == SensitivePolicy::Block {
            let report = assess_sensitivity(text);
            if report.flagged {
                return CaptureOutcome::BlockedSensitive {
                    reasons: report.reasons,
                };
            }
        }

        let item = match ClipboardItem::new_local(&self.device_id, &self.device_name, text, now_ms)
        {
            Ok(item) => item,
            Err(_) => return CaptureOutcome::Empty,
        };
        let added = self.history.add(item.clone(), EntrySource::Local, now_ms);
        self.last_local_capture_hash = Some(hash);
        if let Some(retention) = self.policy.retention_ms {
            self.history.enforce_retention(now_ms, retention);
        }
        if added {
            CaptureOutcome::Stored { item }
        } else {
            // Identical to the most recent history entry (for example after a
            // pause/resume); nothing new to broadcast.
            CaptureOutcome::Unchanged
        }
    }

    /// Create an item for an explicit user-initiated "Send" action.
    ///
    /// Manual sends bypass the automatic dedupe and sensitive-content block
    /// (the user is looking at the content and chose to send it), but the item
    /// is still validated and stored locally.
    pub fn manual_item(&mut self, text: &str, now_ms: u64) -> Result<ClipboardItem> {
        let item = ClipboardItem::new_local(&self.device_id, &self.device_name, text, now_ms)?;
        self.history.add(item.clone(), EntrySource::Local, now_ms);
        self.last_local_capture_hash = Some(item.content_hash.clone());
        Ok(item)
    }

    /// Forget the locally-known clipboard state (e.g. after the user pauses
    /// clipboard sync or clears the clipboard).
    pub fn forget_clipboard_state(&mut self) {
        self.current_clipboard_hash = None;
        self.last_local_capture_hash = None;
    }

    /// Validate and store a clipboard item received from an authenticated peer
    /// whose static-key device id is `peer_device_id`.
    pub fn receive_remote(
        &mut self,
        item: ClipboardItem,
        peer_device_id: &str,
        now_ms: u64,
    ) -> RemoteOutcome {
        if let Err(e) = item.validate() {
            return RemoteOutcome::Rejected {
                reason: e.to_string(),
            };
        }
        // Protocol v1 is pairwise: the origin must be the peer that sent it.
        if item.origin_device_id != peer_device_id {
            return RemoteOutcome::Rejected {
                reason: "origin device does not match authenticated peer".into(),
            };
        }
        if item.origin_device_id == self.device_id {
            return RemoteOutcome::Rejected {
                reason: "refusing to accept our own item from a peer".into(),
            };
        }
        if self.history.contains_id(&item.id) {
            return RemoteOutcome::Duplicate;
        }
        if self.history.latest_has_hash(&item.content_hash) {
            return RemoteOutcome::Duplicate;
        }
        if self.current_clipboard_hash.as_deref() == Some(item.content_hash.as_str()) {
            return RemoteOutcome::Duplicate;
        }
        if self.policy.sensitive == SensitivePolicy::Block {
            let report = assess_sensitivity(&item.text);
            if report.flagged {
                return RemoteOutcome::BlockedSensitive {
                    reasons: report.reasons,
                };
            }
        }
        let source = EntrySource::Remote {
            device_id: peer_device_id.to_string(),
            device_name: item.origin_device_name.clone(),
        };
        if !self.history.add(item.clone(), source, now_ms) {
            return RemoteOutcome::Duplicate;
        }
        if let Some(retention) = self.policy.retention_ms {
            self.history.enforce_retention(now_ms, retention);
        }
        RemoteOutcome::Stored { item }
    }

    /// Record that a remote item was placed on the local clipboard. Subsequent
    /// clipboard notifications carrying the same text are treated as unchanged
    /// instead of being synced back to peers.
    pub fn note_applied_to_clipboard(&mut self, item: &ClipboardItem) {
        self.current_clipboard_hash = Some(item.content_hash.clone());
    }

    /// Current clipboard content hash known to the engine, if any.
    pub fn current_clipboard_hash(&self) -> Option<&str> {
        self.current_clipboard_hash.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::AckStatus;

    fn engine(id: &[u8; 32], name: &str) -> SyncEngine {
        let identity = Identity::generate(name, crate::identity::Platform::Windows).unwrap();
        let _ = id;
        let history = History::new(100);
        SyncEngine::from_identity(&identity, history, SyncPolicy::default())
    }

    fn peer_id(engine: &SyncEngine) -> String {
        let mut bytes = [0u8; 32];
        let raw = engine.device_id().as_bytes();
        for (i, slot) in bytes.iter_mut().enumerate() {
            *slot = raw[i % raw.len()];
        }
        crate::identity::device_id_from_public(&bytes)
    }

    fn remote_item(origin: &str, origin_name: &str, text: &str, at_ms: u64) -> ClipboardItem {
        ClipboardItem::new_local(origin, origin_name, text, at_ms).unwrap()
    }

    #[test]
    fn capture_stores_and_ignores_duplicate_notifications() {
        let mut e = engine(&[1u8; 32], "PC");
        let out = e.capture_local("hello world", 100);
        let item = out.item().unwrap().clone();
        assert_eq!(item.text, "hello world");
        assert_eq!(e.history().len(), 1);

        // Same clipboard state reported again: unchanged, not broadcast again.
        assert_eq!(
            e.capture_local("hello world", 110),
            CaptureOutcome::Unchanged
        );
        assert_eq!(e.history().len(), 1);

        assert_eq!(e.capture_local("", 120), CaptureOutcome::Empty);
        let huge = "x".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(
            e.capture_local(&huge, 130),
            CaptureOutcome::TooLarge { bytes: huge.len() }
        );
        assert_eq!(e.history().len(), 1);
    }

    #[test]
    fn sensitive_content_is_blocked_and_not_stored_by_default() {
        let mut e = engine(&[1u8; 32], "PC");
        let out = e.capture_local("password = hunter2", 100);
        match out {
            CaptureOutcome::BlockedSensitive { reasons } => {
                assert!(reasons.contains(&"secret_assignment"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(e.history().is_empty());
        // The blocked state is remembered: repeating it is unchanged, not re-evaluated.
        assert_eq!(
            e.capture_local("password = hunter2", 110),
            CaptureOutcome::Unchanged
        );

        // After opting in, new sensitive content is allowed.
        e.set_sensitive_policy(SensitivePolicy::Allow);
        let allowed = e.capture_local("ghp_abcdefghijklmnopqrstuvwxyz0123456789", 120);
        assert!(matches!(allowed, CaptureOutcome::Stored { .. }));
        assert_eq!(e.history().len(), 1);
    }

    #[test]
    fn remote_items_are_validated_deduped_and_do_not_echo() {
        let mut e = engine(&[2u8; 32], "PC");
        let phone_pub = [9u8; 32];
        let phone = crate::identity::device_id_from_public(&phone_pub);
        let item = remote_item(&phone, "Phone", "from phone", 50);

        let first = e.receive_remote(item.clone(), &phone, 100);
        assert_eq!(first, RemoteOutcome::Stored { item: item.clone() });
        assert_eq!(e.history().len(), 1);
        assert_eq!(
            e.history().latest().unwrap().item.origin_device_name,
            "Phone"
        );

        // Duplicate id.
        assert_eq!(
            e.receive_remote(item.clone(), &phone, 110),
            RemoteOutcome::Duplicate
        );

        // Applying it locally and then seeing the OS notification must not loop.
        e.note_applied_to_clipboard(&item);
        assert_eq!(
            e.capture_local("from phone", 120),
            CaptureOutcome::Unchanged
        );
        assert_eq!(e.history().len(), 1);

        // Same content under a new id from the peer is still a duplicate.
        let mut clone = remote_item(&phone, "Phone", "from phone", 51);
        clone.id = "c".repeat(32);
        assert_eq!(
            e.receive_remote(clone, &phone, 130),
            RemoteOutcome::Duplicate
        );

        // Spoofed origin is rejected.
        let spoof = remote_item("d".repeat(32).as_str(), "PC", "spoofed", 60);
        assert!(matches!(
            e.receive_remote(spoof, &phone, 140),
            RemoteOutcome::Rejected { .. }
        ));

        // Tampered content is rejected.
        let mut tampered = remote_item(&phone, "Phone", "original", 61);
        tampered.text = "changed".into();
        assert!(matches!(
            e.receive_remote(tampered, &phone, 150),
            RemoteOutcome::Rejected { .. }
        ));

        // Sensitive remote item is blocked by default.
        let mut secret = remote_item(&phone, "Phone", "password = hunter2", 62);
        secret.kind = crate::model::classify(&secret.text);
        secret.content_hash = secret.compute_hash();
        assert!(matches!(
            e.receive_remote(secret, &phone, 160),
            RemoteOutcome::BlockedSensitive { .. }
        ));
        assert_eq!(e.history().len(), 1);
    }

    #[test]
    fn local_copy_of_same_text_as_current_clipboard_is_not_stored_again() {
        let mut e = engine(&[3u8; 32], "PC");
        let phone = crate::identity::device_id_from_public(&[4u8; 32]);
        let item = remote_item(&phone, "Phone", "shared text", 50);
        e.receive_remote(item.clone(), &phone, 100);
        e.note_applied_to_clipboard(&item);
        assert_eq!(
            e.capture_local("shared text", 120),
            CaptureOutcome::Unchanged
        );

        // Something new is captured; the same old text copied after that is a
        // legitimate new local copy.
        assert!(matches!(
            e.capture_local("something new", 130),
            CaptureOutcome::Stored { .. }
        ));
        assert!(matches!(
            e.capture_local("shared text", 140),
            CaptureOutcome::Stored { .. }
        ));
        assert_eq!(e.history().len(), 3);
    }

    #[test]
    fn manual_send_bypasses_block_and_dedupe() {
        let mut e = engine(&[5u8; 32], "PC");
        let item = e.manual_item("password = hunter2", 100).unwrap();
        assert_eq!(item.text, "password = hunter2");
        assert_eq!(e.history().len(), 1);
        assert!(e.manual_item("", 110).is_err());
        assert!(e.manual_item(&"y".repeat(MAX_TEXT_BYTES + 1), 120).is_err());
    }

    #[test]
    fn forgetting_clipboard_state_allows_re_capture() {
        let mut e = engine(&[6u8; 32], "PC");
        assert!(matches!(
            e.capture_local("abc", 1),
            CaptureOutcome::Stored { .. }
        ));
        assert_eq!(e.capture_local("abc", 2), CaptureOutcome::Unchanged);
        e.forget_clipboard_state();
        // After a pause, the same text is still the latest history entry, so
        // there is nothing new to broadcast; the clipboard state is re-learned.
        assert_eq!(e.capture_local("abc", 3), CaptureOutcome::Unchanged);
        assert_eq!(e.history().len(), 1);
        assert!(matches!(
            e.capture_local("abcd", 4),
            CaptureOutcome::Stored { .. }
        ));
    }

    #[test]
    fn ack_reason_and_peer_id_helper_are_consistent() {
        let e = engine(&[7u8; 32], "PC");
        assert_eq!(peer_id(&e).len(), 32);
        let blocked = RemoteOutcome::BlockedSensitive {
            reasons: vec!["jwt"],
        };
        assert_eq!(blocked.ack_reason().as_deref(), Some("jwt"));
        let rejected = RemoteOutcome::Rejected {
            reason: "bad".into(),
        };
        assert_eq!(rejected.ack_reason().as_deref(), Some("bad"));
        let sentinel = AckStatus::Duplicate;
        assert_eq!(sentinel, AckStatus::Duplicate);
    }
}
