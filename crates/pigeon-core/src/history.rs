//! Local clipboard history.
//!
//! History is strictly local: it is never synced as a whole, only individual
//! clipboard items travel between devices. Users can search, filter, pin,
//! favourite and organise entries into named collections, and retention rules
//! bound how long unpinned entries live.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{ClipboardItem, ContentKind};
use crate::{Error, Result};

pub const HISTORY_VERSION: u32 = 1;
pub const DEFAULT_MAX_ENTRIES: usize = 500;

/// Where an item entered the local history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntrySource {
    /// Copied on this device.
    Local,
    /// Received from a paired device.
    Remote {
        device_id: String,
        device_name: String,
    },
}

impl EntrySource {
    pub fn is_local(&self) -> bool {
        matches!(self, EntrySource::Local)
    }

    pub fn remote_device_id(&self) -> Option<&str> {
        match self {
            EntrySource::Remote { device_id, .. } => Some(device_id),
            EntrySource::Local => None,
        }
    }
}

/// One history row: the synced item plus local-only organisation metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub item: ClipboardItem,
    pub source: EntrySource,
    /// Unix milliseconds when this device stored the entry.
    pub received_at_ms: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub collection: Option<String>,
}

impl HistoryEntry {
    pub fn id(&self) -> &str {
        &self.item.id
    }

    /// Short single-line preview for lists. Never includes control characters.
    pub fn preview(&self, max_chars: usize) -> String {
        let mut out = String::new();
        for (count, ch) in self.item.text.chars().enumerate() {
            if count >= max_chars {
                out.push('…');
                break;
            }
            if ch.is_whitespace() {
                out.push(' ');
            } else if ch.is_control() {
                // skip
            } else {
                out.push(ch);
            }
        }
        out.trim_end().to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceFilter {
    #[default]
    All,
    Local,
    Remote,
    Pinned,
    Favorites,
}

/// Query parameters for [`History::search`]. All criteria are ANDed.
#[derive(Debug, Clone, Default)]
pub struct HistoryFilter {
    /// Whitespace-separated terms; every term must match (case-insensitive).
    pub query: Option<String>,
    pub kind: Option<ContentKind>,
    pub source: SourceFilter,
    /// Exact, case-insensitive collection name.
    pub collection: Option<String>,
    /// Maximum number of entries to return.
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistoryFile {
    version: u32,
    #[serde(default)]
    max_entries: usize,
    #[serde(default)]
    entries: Vec<HistoryEntry>,
}

/// Local clipboard history store.
#[derive(Debug, Clone)]
pub struct History {
    entries: Vec<HistoryEntry>,
    max_entries: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ENTRIES)
    }
}

impl History {
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_entries: max_entries.max(1),
        }
    }

    pub fn load_or_default(path: &Path, fallback_max_entries: usize) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::new(fallback_max_entries));
        }
        let raw = fs::read_to_string(path)?;
        let file: HistoryFile = serde_json::from_str(&raw)?;
        if file.version != HISTORY_VERSION {
            return Err(Error::Protocol(format!(
                "unsupported history version {}",
                file.version
            )));
        }
        let max_entries = if file.max_entries == 0 {
            fallback_max_entries
        } else {
            file.max_entries
        };
        let mut history = Self {
            entries: file.entries,
            max_entries: max_entries.max(1),
        };
        history.enforce_capacity();
        Ok(history)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = HistoryFile {
            version: HISTORY_VERSION,
            max_entries: self.max_entries,
            entries: self.entries.clone(),
        };
        let json = serde_json::to_string_pretty(&file)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    pub fn set_max_entries(&mut self, max_entries: usize) {
        self.max_entries = max_entries.max(1);
        self.enforce_capacity();
    }

    /// Entries in insertion order (oldest first).
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&HistoryEntry> {
        self.entries.iter().find(|e| e.item.id == id)
    }

    pub fn contains_id(&self, id: &str) -> bool {
        self.entries.iter().any(|e| e.item.id == id)
    }

    /// The most recently added entry, if any.
    pub fn latest(&self) -> Option<&HistoryEntry> {
        self.entries.last()
    }

    /// True when the latest entry has the same content hash as `hash`.
    pub fn latest_has_hash(&self, hash: &str) -> bool {
        self.entries
            .last()
            .map(|e| e.item.content_hash == hash)
            .unwrap_or(false)
    }

    /// Add an item unless its id already exists. Returns `true` when stored.
    ///
    /// Adding the same content as the most recent entry is not added again
    /// (this keeps rapid OS clipboard notifications from spamming history).
    pub fn add(&mut self, item: ClipboardItem, source: EntrySource, received_at_ms: u64) -> bool {
        if self.entries.iter().any(|e| e.item.id == item.id) {
            return false;
        }
        if self.latest_has_hash(&item.content_hash) {
            return false;
        }
        self.entries.push(HistoryEntry {
            item,
            source,
            received_at_ms,
            pinned: false,
            favorite: false,
            collection: None,
        });
        self.enforce_capacity();
        true
    }

    /// Remove an entry by id. Returns `true` if it existed.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.item.id != id);
        self.entries.len() != before
    }

    /// Remove all entries that are not pinned and not favourite.
    pub fn clear_unpinned(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| e.pinned || e.favorite);
        before - self.entries.len()
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> bool {
        match self.entries.iter_mut().find(|e| e.item.id == id) {
            Some(entry) => {
                entry.pinned = pinned;
                true
            }
            None => false,
        }
    }

    pub fn set_favorite(&mut self, id: &str, favorite: bool) -> bool {
        match self.entries.iter_mut().find(|e| e.item.id == id) {
            Some(entry) => {
                entry.favorite = favorite;
                true
            }
            None => false,
        }
    }

    /// Assign (or clear) a collection label. Label is trimmed; empty clears.
    pub fn set_collection(&mut self, id: &str, collection: Option<&str>) -> bool {
        let cleaned = collection
            .map(|c| {
                c.trim()
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(48)
                    .collect::<String>()
            })
            .filter(|c| !c.is_empty());
        match self.entries.iter_mut().find(|e| e.item.id == id) {
            Some(entry) => {
                entry.collection = cleaned;
                true
            }
            None => false,
        }
    }

    /// Distinct collection names in alphabetical order.
    pub fn collections(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .entries
            .iter()
            .filter_map(|e| e.collection.clone())
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }

    /// Search history, newest first. Pinned entries sort before unpinned when
    /// the query itself does not prescribe an order.
    pub fn search(&self, filter: &HistoryFilter) -> Vec<HistoryEntry> {
        let terms: Vec<String> = filter
            .query
            .as_deref()
            .map(|q| {
                q.split_whitespace()
                    .map(|t| t.to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let collection_filter = filter
            .collection
            .as_deref()
            .map(|c| c.trim().to_lowercase())
            .filter(|c| !c.is_empty());

        let mut results: Vec<&HistoryEntry> = self
            .entries
            .iter()
            .filter(|entry| match filter.source {
                SourceFilter::All => true,
                SourceFilter::Local => entry.source.is_local(),
                SourceFilter::Remote => !entry.source.is_local(),
                SourceFilter::Pinned => entry.pinned,
                SourceFilter::Favorites => entry.favorite,
            })
            .filter(|entry| filter.kind.map(|k| entry.item.kind == k).unwrap_or(true))
            .filter(|entry| {
                collection_filter
                    .as_deref()
                    .map(|c| {
                        entry
                            .collection
                            .as_deref()
                            .map(|ec| ec.to_lowercase() == c)
                            .unwrap_or(false)
                    })
                    .unwrap_or(true)
            })
            .filter(|entry| {
                if terms.is_empty() {
                    return true;
                }
                let haystack = entry.item.text.to_lowercase();
                let device = entry.item.origin_device_name.to_lowercase();
                let sender = match &entry.source {
                    EntrySource::Local => String::new(),
                    EntrySource::Remote { device_name, .. } => device_name.to_lowercase(),
                };
                terms
                    .iter()
                    .all(|t| haystack.contains(t) || device.contains(t) || sender.contains(t))
            })
            .collect();

        // Newest first by received time, then created time, then insertion order.
        results.sort_by(|a, b| {
            b.received_at_ms
                .cmp(&a.received_at_ms)
                .then_with(|| b.item.created_at_ms.cmp(&a.item.created_at_ms))
                .then_with(|| b.pinned.cmp(&a.pinned))
        });
        if let Some(limit) = filter.limit {
            results.truncate(limit);
        }
        results.into_iter().cloned().collect()
    }

    /// Drop entries older than `retention_ms` relative to `now_ms`, except
    /// pinned and favourite entries. Returns the number removed.
    pub fn enforce_retention(&mut self, now_ms: u64, retention_ms: u64) -> usize {
        let cutoff = now_ms.saturating_sub(retention_ms);
        let before = self.entries.len();
        self.entries
            .retain(|e| e.pinned || e.favorite || e.received_at_ms >= cutoff);
        before - self.entries.len()
    }

    fn enforce_capacity(&mut self) {
        while self.entries.len() > self.max_entries {
            // Drop the oldest entry that is neither pinned nor favourite.
            let victim = self.entries.iter().position(|e| !e.pinned && !e.favorite);
            match victim {
                Some(index) => {
                    self.entries.remove(index);
                }
                None => break,
            }
        }
    }
}

/// Convenience for UIs that want a recent-entries list without a query.
pub fn recent(history: &History, limit: usize) -> Vec<HistoryEntry> {
    let mut entries: Vec<HistoryEntry> = history.entries().to_vec();
    entries.sort_by_key(|e| std::cmp::Reverse(e.received_at_ms));
    entries.truncate(limit);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Identity, Platform};

    fn item(text: &str, now: u64) -> ClipboardItem {
        ClipboardItem::new_local("a".repeat(32), "PC", text, now).unwrap()
    }

    fn local_history() -> History {
        let mut h = History::new(10);
        assert!(h.add(item("first note", 100), EntrySource::Local, 100));
        assert!(h.add(
            item("https://example.com/rust", 200),
            EntrySource::Local,
            200
        ));
        assert!(h.add(
            item("fn main() {\n    println!(\"hi\");\n}", 300),
            EntrySource::Remote {
                device_id: "b".repeat(32),
                device_name: "Pixel 9".into(),
            },
            300,
        ));
        h
    }

    #[test]
    fn add_dedupes_ids_and_recent_content() {
        let mut h = local_history();
        assert_eq!(h.len(), 3);
        let dup = h.entries()[0].item.clone();
        assert!(!h.add(dup, EntrySource::Local, 400)); // duplicate id
                                                       // Latest is the code snippet, so re-copying "first note" later is a
                                                       // legitimate new entry...
        assert!(h.add(item("first note", 500), EntrySource::Local, 500));
        assert_eq!(h.len(), 4);
        // ...but repeating the latest content immediately is not stored again.
        let latest = h.latest().unwrap().item.text.clone();
        assert!(!h.add(item(&latest, 600), EntrySource::Local, 600));
        assert_eq!(h.len(), 4);
    }

    #[test]
    fn search_matches_terms_kind_source_and_collection() {
        let mut h = local_history();
        let link_id = h
            .entries()
            .iter()
            .find(|e| e.item.text.contains("example.com"))
            .unwrap()
            .item
            .id
            .clone();
        assert!(h.set_pinned(&link_id, true));
        assert!(h.set_favorite(&link_id, true));
        assert!(h.set_collection(&link_id, Some("  Reading  ")));

        let all = h.search(&HistoryFilter::default());
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].item.text, "fn main() {\n    println!(\"hi\");\n}");

        let links = h.search(&HistoryFilter {
            kind: Some(ContentKind::Link),
            ..Default::default()
        });
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].item.id, link_id);

        let remote = h.search(&HistoryFilter {
            source: SourceFilter::Remote,
            ..Default::default()
        });
        assert_eq!(remote.len(), 1);
        assert_eq!(remote[0].item.origin_device_name, "PC");
        assert_eq!(
            remote[0].source.remote_device_id(),
            Some("b".repeat(32).as_str())
        );

        let pinned = h.search(&HistoryFilter {
            source: SourceFilter::Pinned,
            ..Default::default()
        });
        assert_eq!(pinned.len(), 1);

        let collection = h.search(&HistoryFilter {
            collection: Some("reading".into()),
            ..Default::default()
        });
        assert_eq!(collection.len(), 1);
        assert_eq!(h.collections(), vec!["Reading".to_string()]);

        let multi_term = h.search(&HistoryFilter {
            query: Some("EXAMPLE rust".into()),
            ..Default::default()
        });
        assert_eq!(multi_term.len(), 1);

        let by_device = h.search(&HistoryFilter {
            query: Some("pixel".into()),
            ..Default::default()
        });
        assert_eq!(by_device.len(), 1);

        let limited = h.search(&HistoryFilter {
            limit: Some(1),
            ..Default::default()
        });
        assert_eq!(limited.len(), 1);
    }

    #[test]
    fn retention_and_capacity_protect_pinned_and_favorites() {
        let mut h = local_history();
        let oldest = h.entries()[0].item.id.clone();
        let middle = h.entries()[1].item.id.clone();
        assert!(h.set_pinned(&oldest, true));
        assert!(h.set_favorite(&middle, true));
        assert_eq!(h.enforce_retention(1_000, 500), 1); // cutoff 500: drops code entry (300), keeps 100/200 pinned/fav
        assert_eq!(h.len(), 2);

        h.set_max_entries(1);
        // Only the unpinned/unfavourite one can be dropped; pinned+favorite stay.
        assert_eq!(h.len(), 2);
        assert!(h.clear_unpinned() == 0);
        h.set_pinned(&oldest, false);
        assert_eq!(h.clear_unpinned(), 1);
        assert_eq!(h.len(), 1);
        assert_eq!(h.entries()[0].item.id, middle);
    }

    #[test]
    fn persistence_roundtrips() {
        let dir =
            std::env::temp_dir().join(format!("pigeon-history-{}-{}", std::process::id(), 77));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("history.json");
        let mut h = local_history();
        let id = h.entries()[2].item.id.clone();
        h.set_pinned(&id, true);
        h.set_collection(&id, Some("Snippets"));
        h.save(&path).unwrap();
        let loaded = History::load_or_default(&path, 10).unwrap();
        assert_eq!(loaded.len(), 3);
        assert!(loaded.get(&id).unwrap().pinned);
        assert_eq!(
            loaded.get(&id).unwrap().collection.as_deref(),
            Some("Snippets")
        );
        assert!(matches!(
            loaded.entries()[2].source,
            EntrySource::Remote { .. }
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_strips_control_characters() {
        let entry = HistoryEntry {
            item: item("line1\nline2\t\u{0007}end", 1),
            source: EntrySource::Local,
            received_at_ms: 1,
            pinned: false,
            favorite: false,
            collection: None,
        };
        assert_eq!(entry.preview(50), "line1 line2 end");
        assert_eq!(entry.preview(5), "line1…");
    }

    #[test]
    fn unused_identity_import_is_kept_alive_for_docs() {
        let _ = Identity::generate("x", Platform::Windows).unwrap();
    }
}
