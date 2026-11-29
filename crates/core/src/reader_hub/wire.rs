//! JSON exchanged with reader-hub; field names match the server's `wire.go`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncRequest {
    pub updates: Vec<Update>,
    pub held: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    SetPosition,
    MarkRead,
    MarkUnread,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub id: String,
    pub document_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle_token: Option<String>,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub libraries: Vec<LibraryDef>,
    pub documents: Vec<Document>,
    pub tokens: BTreeMap<String, i64>,
    pub count: usize,
    pub complete: bool,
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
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
    pub state: State,
    pub ranks: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub cycle: i64,
    /// unread | reading | read
    pub status: String,
    pub position: Position,
    pub position_rev: i64,
    pub position_write_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReplyError {
    Malformed,
    Incomplete,
}

/// Parses a sync reply, refusing truncated or partial manifests.
pub fn parse_reply(body: &[u8]) -> Result<Manifest, ReplyError> {
    let m: Manifest = serde_json::from_slice(body).map_err(|_| ReplyError::Malformed)?;
    if !m.complete || m.documents.len() != m.count {
        return Err(ReplyError::Incomplete);
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/reader_hub/manifest.json");

    #[test]
    fn manifest_fixture_round_trips() {
        let m = parse_reply(FIXTURE.as_bytes()).unwrap();
        assert_eq!(m.documents.len(), 2);
        assert_eq!(m.tokens["tok-1"], 3);
        assert_eq!(m.documents[0].ranks["readeck-unread"], 0);
        let again: Manifest = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(again, m);
    }

    #[test]
    fn incomplete_reply_is_rejected() {
        let not_complete = FIXTURE.replace("\"complete\":true", "\"complete\":false");
        assert_eq!(parse_reply(not_complete.as_bytes()), Err(ReplyError::Incomplete));
        let bad_count = FIXTURE.replace("\"count\":2", "\"count\":3");
        assert_eq!(parse_reply(bad_count.as_bytes()), Err(ReplyError::Incomplete));
        let half = &FIXTURE.as_bytes()[..FIXTURE.len() / 2];
        assert_eq!(parse_reply(half), Err(ReplyError::Malformed));
    }

    #[test]
    fn update_serializes_like_wire_go() {
        let u = Update {
            id: "u".into(),
            document_id: "d".into(),
            cycle: None,
            cycle_token: Some("t".into()),
            kind: Kind::MarkUnread,
            position: None,
            new_cycle_token: Some("n".into()),
            base_rev: 1,
            prev_write_id: "".into(),
        };
        let v: serde_json::Value = serde_json::to_value(&u).unwrap();
        let o = v.as_object().unwrap();
        assert!(!o.contains_key("cycle") && !o.contains_key("position"));
        assert_eq!(o["kind"], "mark_unread");
        assert_eq!(o["cycle_token"], "t");
        assert_eq!(o["new_cycle_token"], "n");
    }
}
