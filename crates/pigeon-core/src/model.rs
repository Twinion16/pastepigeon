use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Maximum UTF-8 size of a single clipboard text item in protocol v1.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Text,
    Link,
    Code,
}

/// A clipboard item as it travels between devices.
///
/// History-only metadata (pin, favourite, collection) lives in
/// [`crate::history::HistoryEntry`] and is never synced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    /// 32 lowercase hex characters, random per copy.
    pub id: String,
    /// Device where the user originally copied the content (32 hex chars).
    pub origin_device_id: String,
    /// Human-friendly name of the origin device at copy time.
    pub origin_device_name: String,
    pub kind: ContentKind,
    /// Lowercase hex BLAKE3 of `text.as_bytes()`.
    pub content_hash: String,
    pub text: String,
    /// Unix milliseconds on the origin device.
    pub created_at_ms: u64,
}

impl ClipboardItem {
    /// Create a locally-copied item, assigning a fresh random id.
    pub fn new_local(
        origin_device_id: impl Into<String>,
        origin_device_name: impl Into<String>,
        text: impl Into<String>,
        created_at_ms: u64,
    ) -> Result<Self> {
        let text = text.into();
        if text.is_empty() {
            return Err(Error::InvalidItem("clipboard text is empty".into()));
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(Error::InvalidItem(format!(
                "clipboard text is {} bytes, limit is {MAX_TEXT_BYTES}",
                text.len()
            )));
        }
        let mut id = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut id);
        Ok(Self {
            id: hex::encode(id),
            origin_device_id: origin_device_id.into(),
            origin_device_name: origin_device_name.into(),
            kind: classify(&text),
            content_hash: content_hash(&text),
            text,
            created_at_ms,
        })
    }

    /// Recompute the hash from `text`.
    pub fn compute_hash(&self) -> String {
        content_hash(&self.text)
    }

    /// Structural validation for items received from a peer.
    pub fn validate(&self) -> Result<()> {
        if !is_hex_id(&self.id) {
            return Err(Error::InvalidItem("id must be 32 hex characters".into()));
        }
        if !is_hex_id(&self.origin_device_id) {
            return Err(Error::InvalidItem(
                "origin_device_id must be 32 hex characters".into(),
            ));
        }
        if self.origin_device_name.is_empty() || self.origin_device_name.len() > 128 {
            return Err(Error::InvalidItem("invalid origin device name".into()));
        }
        if self.text.is_empty() {
            return Err(Error::InvalidItem("text is empty".into()));
        }
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(Error::InvalidItem("text exceeds limit".into()));
        }
        if self.content_hash.len() != 64
            || !self
                .content_hash
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(Error::InvalidItem("malformed content hash".into()));
        }
        if self.content_hash != self.compute_hash() {
            return Err(Error::InvalidItem("content hash mismatch".into()));
        }
        // The kind is a convenience hint; reject only values the classifier
        // would never produce for this text.
        if self.kind != classify(&self.text) {
            return Err(Error::InvalidItem(
                "kind does not match clipboard content".into(),
            ));
        }
        Ok(())
    }
}

pub fn content_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

pub fn is_hex_id(value: &str) -> bool {
    value.len() == 32
        && value
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Best-effort classification used for labels, filters and previews.
///
/// This is a UI hint, not a security boundary.
pub fn classify(text: &str) -> ContentKind {
    let trimmed = text.trim();
    if is_single_url(trimmed) {
        return ContentKind::Link;
    }
    if looks_like_code(text) {
        return ContentKind::Code;
    }
    ContentKind::Text
}

fn is_single_url(trimmed: &str) -> bool {
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let rest = trimmed.split_once("://").map(|(_, r)| r).unwrap_or("");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
}

fn looks_like_code(text: &str) -> bool {
    if !text.contains('\n') {
        return false;
    }
    let trimmed = text.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return false;
    }
    const MARKERS: &[&str] = &[
        "fn ",
        "def ",
        "function ",
        "class ",
        "import ",
        "#include",
        "public ",
        "private ",
        "const ",
        "let ",
        "var ",
        "return ",
        "=>",
        "{\n",
        "{\r\n",
        ";\n",
        ";\r\n",
        "</",
    ];
    if MARKERS.iter().any(|m| text.contains(m)) {
        return true;
    }
    // Indented blocks with punctuation-heavy lines are usually code or config.
    let indented = text
        .lines()
        .filter(|l| l.starts_with("  ") || l.starts_with('\t'))
        .count();
    let lines = text.lines().count();
    indented >= 2 && lines >= 3 && (text.contains('{') || text.contains('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_examples() {
        assert_eq!(classify("https://example.com/path?q=1"), ContentKind::Link);
        assert_eq!(classify("hello world"), ContentKind::Text);
        assert_eq!(
            classify("https://example.com has spaces"),
            ContentKind::Text
        );
        assert_eq!(
            classify("fn main() {\n    println!(\"hi\");\n}"),
            ContentKind::Code
        );
        assert_eq!(classify("line one\nline two"), ContentKind::Text);
    }

    #[test]
    fn local_item_is_valid() {
        let item = ClipboardItem::new_local("a".repeat(32), "PC", "hello", 42).unwrap();
        item.validate().unwrap();
        assert_eq!(item.kind, ContentKind::Text);
        assert_ne!(
            item.id,
            ClipboardItem::new_local("a".repeat(32), "PC", "hello", 43)
                .unwrap()
                .id
        );
    }

    #[test]
    fn tampered_hash_is_rejected() {
        let mut item = ClipboardItem::new_local("a".repeat(32), "PC", "hello", 42).unwrap();
        item.text = "changed".into();
        assert!(item.validate().is_err());
    }

    #[test]
    fn empty_and_oversized_text_are_rejected() {
        assert!(ClipboardItem::new_local("a".repeat(32), "PC", "", 1).is_err());
        assert!(
            ClipboardItem::new_local("a".repeat(32), "PC", "x".repeat(MAX_TEXT_BYTES + 1), 1)
                .is_err()
        );
        assert!(
            ClipboardItem::new_local("a".repeat(32), "PC", "x".repeat(MAX_TEXT_BYTES), 1).is_ok()
        );
    }

    #[test]
    fn multiline_plain_text_stays_text() {
        assert_eq!(
            classify("first line\nsecond line\nthird line"),
            ContentKind::Text
        );
    }
}
