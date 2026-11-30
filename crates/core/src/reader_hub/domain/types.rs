//! The sync domain's own types. The serde derives serve the client state file only;
//! the server's JSON is mirrored outside the domain.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The updates the client sends, and the files it holds (document ID → file version).
#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub updates: Vec<Update>,
    pub held: BTreeMap<String, String>,
    pub saves: Vec<SaveRequest>,
}

/// A link to save to Readeck, queued until the server answers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveRequest {
    pub id: String,
    pub url: String,
}

/// The server's answer to a `SaveRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveResult {
    pub id: String,
    /// Why it was refused; None if saved.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    SetPosition,
    MarkRead,
    MarkUnread,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub id: String,
    pub document_id: String,
    pub cycle: Option<i64>,
    pub cycle_token: Option<String>,
    pub kind: Kind,
    pub position: Option<Position>,
    pub new_cycle_token: Option<String>,
    pub base_rev: i64,
    pub prev_write_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub format: u32,
    pub file: String,
    pub spine: usize,
    pub fraction: f64,
    pub approximate: bool,
}

/// The server's reconciled answer to a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub libraries: Vec<LibraryDef>,
    #[serde(default)]
    pub groups: Vec<GroupDef>,
    pub documents: Vec<ServerDoc>,
    pub tokens: BTreeMap<String, i64>,
    /// The saves handled; the others are not yet.
    #[serde(default)]
    pub saves: Vec<SaveResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SortKey {
    pub field: String,
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryDef {
    pub id: String,
    pub name: String,
    pub sources: Vec<String>,
    pub labels: Vec<String>,
    pub status: String,
    pub sort: Vec<SortKey>,
    /// The ID of its group in `groups`, or empty.
    #[serde(default)]
    pub group: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupDef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerDoc {
    pub id: String,
    pub source: String,
    pub title: String,
    pub site: String,
    pub lang: String,
    pub description: String,
    pub authors: Vec<String>,
    pub labels: Vec<String>,
    /// RFC 3339, kept as the server sent it.
    pub added_at: String,
    pub file: String,
    pub file_size: u64,
    #[serde(default)]
    pub series: String,
    /// 0: none.
    #[serde(default)]
    pub series_index: f64,
    pub state: ServerState,
    pub ranks: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerState {
    pub cycle: i64,
    /// unread | reading | read
    pub status: String,
    pub position: Position,
    pub position_rev: i64,
    pub position_write_id: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ClientState {
    pub queue: Vec<Update>,
    /// Links to save to Readeck, not yet answered: URL → request ID. The URL is the key so
    /// that a link waiting is never queued twice. (Was `saves`; links queued under that old
    /// key are dropped.)
    #[serde(default)]
    pub pending_links: BTreeMap<String, String>,
    pub docs: BTreeMap<String, DocState>,
    pub tokens: BTreeMap<String, i64>,
    pub manifest: Option<Reply>,
    /// Read by tools/e2e to wait for a sync.
    pub last_sync: Option<SyncOutcome>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocState {
    pub adopted: Option<ServerState>,
    pub last_write_id: String,
    pub local: LocalSnapshot,
    pub pending_cycle_token: Option<String>,
}

/// What the client last recorded from Plato for a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalSnapshot {
    pub status: LocalStatus,
    pub position: Option<Position>,
}

/// Ordered as a status progresses within a reading cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LocalStatus {
    New,
    Reading,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncOutcome {
    /// RFC 3339, local time.
    pub at: String,
    pub result: SyncResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncResult {
    Ok,
    Offline,
    Unreachable,
    Unauthorized,
}

/// Plato's current view of a reader-hub document.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalDoc {
    pub id: String,
    pub status: LocalStatus,
    pub position: Option<Position>,
}

/// A `LocalDoc` as Plato reads it: its position is the native one, a byte offset into the
/// file `version`.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeDoc {
    pub id: String,
    pub version: String,
    pub status: LocalStatus,
    pub offset: Option<usize>,
}

/// A `Plan` as Plato applies it, its positions converted to native ones.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NativePlan {
    pub apply_status: Vec<(String, LocalStatus)>,
    /// (document ID, byte offset, pages count)
    pub apply_position: Vec<(String, usize, usize)>,
}

/// What Plato must do after a reply was adopted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    pub apply_status: Vec<(String, LocalStatus)>,
    pub apply_position: Vec<(String, Position)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_hub::test_support::{manifest, without_group_keys};

    #[test]
    fn state_file_with_old_saves_key_loads_empty() {
        let v = serde_json::json!({
            "queue": [], "saves": [{"id": "i", "url": "https://a.example/"}],
            "docs": {}, "tokens": {}, "manifest": null, "last_sync": null
        });
        let s: ClientState = serde_json::from_value(v).unwrap();
        assert!(s.pending_links.is_empty());
    }

    #[test]
    fn old_state_file_loads() {
        let state = ClientState { manifest: Some(manifest()), ..ClientState::default() };
        let mut v = serde_json::to_value(&state).unwrap();
        without_group_keys(&mut v["manifest"]);
        v["manifest"].as_object_mut().unwrap().remove("saves");
        let old: ClientState = serde_json::from_value(v).unwrap();
        assert!(old.pending_links.is_empty());
        let m = old.manifest.unwrap();
        assert!(m.saves.is_empty());
        assert!(m.groups.is_empty());
        assert_eq!(m.libraries.len(), 2);
        assert!(m.documents.iter().all(|d| d.series.is_empty() && d.series_index == 0.0));
    }
}
