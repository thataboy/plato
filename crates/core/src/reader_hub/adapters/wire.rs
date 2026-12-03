//! JSON exchanged with reader-hub; field names match the server's `wire.go`.

use crate::reader_hub::domain::ports::{Hub, HubError};
use crate::reader_hub::domain::types::{self as domain, Batch, Reply};
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncRequest {
    pub updates: Vec<Update>,
    pub held: BTreeMap<String, String>,
    /// Left out when empty: the request stays as an older server knows it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saves: Vec<Save>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Save {
    pub id: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveResult {
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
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
    #[serde(default)]
    pub groups: Vec<GroupDef>,
    pub documents: Vec<Document>,
    pub tokens: BTreeMap<String, i64>,
    /// Absent from an older server's reply.
    #[serde(default)]
    pub saves: Vec<SaveResult>,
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
    #[serde(default)]
    pub series: String,
    /// 0: none.
    #[serde(default)]
    pub series_index: f64,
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

/// Parses a sync reply, refusing truncated, partial or malformed manifests.
pub fn parse_reply(body: &[u8]) -> Result<Reply, HubError> {
    let m: Manifest = serde_json::from_slice(body).map_err(|_| HubError::Incomplete)?;
    if !m.complete || m.documents.len() != m.count {
        return Err(HubError::Incomplete);
    }
    Ok(m.into())
}

/// The reader-hub server over HTTP.
pub struct HttpHub {
    /// None if it could not be built: every call is then Unreachable.
    client: Option<Client>,
    url: String,
    token: String,
}

impl HttpHub {
    pub fn new(url: &str, token: &str) -> Self {
        // ponytail: one 30 s timeout covers downloads too; split it if big files time out.
        // No idle connections kept: the radio goes off between syncs, and a kept connection
        // would then hang until the timeout instead of failing fast as "no network".
        let client = Client::builder()
            .user_agent(crate::reader_hub::user_agent())
            .timeout(std::time::Duration::from_secs(30))
            .pool_max_idle_per_host(0)
            .build()
            .inspect_err(|e| eprintln!("reader-hub: can't build the HTTP client: {e}"))
            .ok();
        HttpHub {
            client,
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }
}

impl HttpHub {
    fn client(&self) -> Result<&Client, HubError> {
        self.client.as_ref().ok_or(HubError::Unreachable)
    }
}

/// 401/403 → Unauthorized; connection failures → NoNetwork; timeouts and other non-2xx →
/// Unreachable.
fn checked(r: reqwest::Result<Response>) -> Result<Response, HubError> {
    let r = r.map_err(|e| {
        if e.is_connect() {
            HubError::NoNetwork
        } else {
            HubError::Unreachable
        }
    })?;
    match r.status().as_u16() {
        401 | 403 => Err(HubError::Unauthorized),
        _ if !r.status().is_success() => Err(HubError::Unreachable),
        _ => Ok(r),
    }
}

impl Hub for HttpHub {
    fn sync(&self, batch: &Batch) -> Result<Reply, HubError> {
        let r = self
            .client()?
            .post(format!("{}/api/v1/sync", self.url))
            .bearer_auth(&self.token)
            .json(&SyncRequest::from(batch))
            .send();
        let body = checked(r)?.bytes().map_err(|_| HubError::Unreachable)?;
        parse_reply(&body)
    }

    fn fetch(&self, version: &str, dest: &Path) -> Result<(), HubError> {
        let r = self
            .client()?
            .get(format!("{}/api/v1/files/{}", self.url, version))
            .bearer_auth(&self.token)
            .send();
        let mut r = checked(r)?;
        let mut f = std::fs::File::create(dest).map_err(|_| HubError::Unreachable)?;
        r.copy_to(&mut f).map_err(|_| HubError::Unreachable)?;
        f.sync_all().map_err(|_| HubError::Unreachable)
    }
}

impl From<&Batch> for SyncRequest {
    fn from(b: &Batch) -> Self {
        SyncRequest {
            updates: b.updates.iter().map(Update::from).collect(),
            held: b.held.clone(),
            saves: b
                .saves
                .iter()
                .map(|s| Save {
                    id: s.id.clone(),
                    url: s.url.clone(),
                })
                .collect(),
        }
    }
}

impl From<&domain::Update> for Update {
    fn from(u: &domain::Update) -> Self {
        Update {
            id: u.id.clone(),
            document_id: u.document_id.clone(),
            cycle: u.cycle,
            cycle_token: u.cycle_token.clone(),
            kind: match u.kind {
                domain::Kind::SetPosition => Kind::SetPosition,
                domain::Kind::MarkRead => Kind::MarkRead,
                domain::Kind::MarkUnread => Kind::MarkUnread,
            },
            position: u.position.clone().map(Position::from),
            new_cycle_token: u.new_cycle_token.clone(),
            base_rev: u.base_rev,
            prev_write_id: u.prev_write_id.clone(),
        }
    }
}

impl From<domain::Position> for Position {
    fn from(p: domain::Position) -> Self {
        let domain::Position {
            format,
            file,
            spine,
            fraction,
            approximate,
        } = p;
        Position {
            format,
            file,
            spine,
            fraction,
            approximate,
        }
    }
}

impl From<Position> for domain::Position {
    fn from(p: Position) -> Self {
        let Position {
            format,
            file,
            spine,
            fraction,
            approximate,
        } = p;
        domain::Position {
            format,
            file,
            spine,
            fraction,
            approximate,
        }
    }
}

impl From<Manifest> for Reply {
    fn from(m: Manifest) -> Self {
        Reply {
            libraries: m.libraries.into_iter().map(Into::into).collect(),
            groups: m.groups.into_iter().map(Into::into).collect(),
            documents: m.documents.into_iter().map(Into::into).collect(),
            tokens: m.tokens,
            saves: m
                .saves
                .into_iter()
                .map(|s| domain::SaveResult {
                    id: s.id,
                    error: (!s.ok).then(|| {
                        s.error.filter(|e| !e.is_empty()).unwrap_or_else(|| "erreur inconnue".into())
                    }),
                })
                .collect(),
        }
    }
}

impl From<GroupDef> for domain::GroupDef {
    fn from(g: GroupDef) -> Self {
        domain::GroupDef {
            id: g.id,
            name: g.name,
        }
    }
}

impl From<LibraryDef> for domain::LibraryDef {
    fn from(l: LibraryDef) -> Self {
        domain::LibraryDef {
            id: l.id,
            name: l.name,
            sources: l.sources,
            labels: l.labels,
            status: l.status,
            sort: l
                .sort
                .into_iter()
                .map(|k| domain::SortKey {
                    field: k.field,
                    desc: k.desc,
                })
                .collect(),
            group: l.group,
        }
    }
}

impl From<Document> for domain::ServerDoc {
    fn from(d: Document) -> Self {
        domain::ServerDoc {
            id: d.id,
            source: d.source,
            title: d.title,
            site: d.site,
            lang: d.lang,
            description: d.description,
            authors: d.authors,
            labels: d.labels,
            added_at: d.added_at,
            file: d.file,
            file_size: d.file_size,
            series: d.series,
            series_index: d.series_index,
            state: domain::ServerState {
                cycle: d.state.cycle,
                status: d.state.status,
                position: d.state.position.into(),
                position_rev: d.state.position_rev,
                position_write_id: d.state.position_write_id,
            },
            ranks: d.ranks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_hub::domain::fixtures::*;
    use crate::reader_hub::test_support::{
        manifest, without_group_keys, TempDir, MANIFEST as FIXTURE,
    };

    #[test]
    fn manifest_fixture_round_trips() {
        let r = parse_reply(FIXTURE.as_bytes()).unwrap();
        assert_eq!(r.documents.len(), 2);
        assert_eq!(r.tokens["tok-1"], 3);
        assert_eq!(r.documents[0].ranks["readeck-unread"], 0);
        let m: Manifest = serde_json::from_str(FIXTURE).unwrap();
        let again: Manifest = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(again, m);
    }

    #[test]
    fn old_manifest_without_new_fields_parses() {
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        without_group_keys(&mut v);
        let r = parse_reply(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(r.groups.is_empty());
        assert!(r.libraries.iter().all(|l| l.group.is_empty()));
        assert!(r
            .documents
            .iter()
            .all(|d| d.series.is_empty() && d.series_index == 0.0));
    }

    #[test]
    fn save_results_parse() {
        // Absent (an older server): nothing handled.
        assert!(parse_reply(FIXTURE.as_bytes()).unwrap().saves.is_empty());
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        v["saves"] = serde_json::json!([
            {"id": "a", "ok": true},
            {"id": "b", "ok": false, "error": "Readeck n'est pas configuré"},
            {"id": "c", "ok": false},
        ]);
        let r = parse_reply(&serde_json::to_vec(&v).unwrap()).unwrap();
        let result = |id: &str, error: Option<&str>| domain::SaveResult {
            id: id.into(),
            error: error.map(Into::into),
        };
        assert_eq!(
            r.saves,
            [
                result("a", None),
                result("b", Some("Readeck n'est pas configuré")),
                result("c", Some("erreur inconnue")),
            ]
        );
    }

    #[test]
    fn saves_are_sent_only_when_queued() {
        let mut b = batch();
        assert!(!serde_json::to_value(SyncRequest::from(&b))
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("saves"));
        b.saves = vec![domain::SaveRequest {
            id: "s".into(),
            url: "https://a.example/".into(),
        }];
        let v = serde_json::to_value(SyncRequest::from(&b)).unwrap();
        assert_eq!(
            v["saves"],
            serde_json::json!([{"id": "s", "url": "https://a.example/"}])
        );
    }

    #[test]
    fn incomplete_reply_is_rejected() {
        let not_complete = FIXTURE.replace("\"complete\":true", "\"complete\":false");
        assert_eq!(
            parse_reply(not_complete.as_bytes()),
            Err(HubError::Incomplete)
        );
        let bad_count = FIXTURE.replace("\"count\":2", "\"count\":3");
        assert_eq!(
            parse_reply(bad_count.as_bytes()),
            Err(HubError::Incomplete)
        );
        let half = &FIXTURE.as_bytes()[..FIXTURE.len() / 2];
        assert_eq!(parse_reply(half), Err(HubError::Incomplete));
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

    #[test]
    fn wire_round_trips_through_domain() {
        let m: Manifest = serde_json::from_str(FIXTURE).unwrap();
        let r = parse_reply(FIXTURE.as_bytes()).unwrap();
        assert_eq!(r.tokens, m.tokens);
        assert_eq!(r.libraries.len(), 2);
        assert_eq!(r.libraries[0].sort[0].field, "added_at");
        assert_eq!(
            r.groups,
            [domain::GroupDef {
                id: "g".into(),
                name: "Auteurs".into()
            }]
        );
        assert_eq!((&*r.libraries[0].group, &*r.libraries[1].group), ("", "g"));
        assert_eq!(
            (&*r.documents[0].series, r.documents[0].series_index),
            ("Arsène Lupin", 2.5)
        );
        assert_eq!(r.documents.len(), m.documents.len());
        for (d, w) in r.documents.iter().zip(&m.documents) {
            assert_eq!((&d.id, &d.file, &d.ranks), (&w.id, &w.file, &w.ranks));
            let (s, ws) = (&d.state, &w.state);
            assert_eq!(
                (s.cycle, &s.status, s.position_rev, &s.position_write_id),
                (ws.cycle, &ws.status, ws.position_rev, &ws.position_write_id)
            );
            assert_eq!(Position::from(s.position.clone()), ws.position);
        }

        let update = |id: &str,
                      kind,
                      position,
                      cycle,
                      cycle_token: Option<&str>,
                      new_token: Option<&str>| {
            domain::Update {
                id: id.into(),
                document_id: "d".into(),
                cycle,
                cycle_token: cycle_token.map(Into::into),
                kind,
                position,
                new_cycle_token: new_token.map(Into::into),
                base_rev: 1,
                prev_write_id: "".into(),
            }
        };
        let batch = Batch {
            updates: vec![
                update(
                    "s",
                    domain::Kind::SetPosition,
                    Some(pos(0.5)),
                    Some(2),
                    None,
                    None,
                ),
                update("r", domain::Kind::MarkRead, None, Some(2), None, None),
                update(
                    "u",
                    domain::Kind::MarkUnread,
                    None,
                    None,
                    Some("t"),
                    Some("n"),
                ),
            ],
            held: held(),
            saves: vec![],
        };
        let v = serde_json::to_value(SyncRequest::from(&batch)).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "updates": [
                    {"id": "s", "document_id": "d", "cycle": 2, "kind": "set_position",
                     "position": {"format": 1, "file": "v1", "spine": 0, "fraction": 0.5, "approximate": true},
                     "base_rev": 1, "prev_write_id": ""},
                    {"id": "r", "document_id": "d", "cycle": 2, "kind": "mark_read",
                     "base_rev": 1, "prev_write_id": ""},
                    // As update_serializes_like_wire_go asserts: no cycle, no position.
                    {"id": "u", "document_id": "d", "cycle_token": "t", "kind": "mark_unread",
                     "new_cycle_token": "n", "base_rev": 1, "prev_write_id": ""},
                ],
                "held": {"d": "v1"},
            })
        );
    }

    /// One HTTP request, head and body; `None` once the client closed the connection.
    fn read_request(reader: &mut impl std::io::BufRead) -> Option<String> {
        let (mut head, mut len) = (String::new(), 0);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                return None;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        head.push_str(&String::from_utf8(body).unwrap());
        Some(head)
    }

    /// Serves `response` to one request on a local port; yields the request received.
    fn serve(response: Vec<u8>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let head = read_request(&mut reader).unwrap();
            reader.get_mut().write_all(&response).unwrap();
            tx.send(head).unwrap();
        });
        (url, rx)
    }

    #[test]
    fn each_sync_opens_a_new_connection() {
        use std::io::{BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (accepted, connections) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                accepted.send(()).unwrap();
                // Keep-alive: answers every request the connection carries.
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.unwrap());
                    while read_request(&mut reader).is_some() {
                        let ok = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{FIXTURE}", FIXTURE.len());
                        reader.get_mut().write_all(ok.as_bytes()).unwrap();
                    }
                });
            }
        });
        let hub = HttpHub::new(&url, "t");
        hub.sync(&batch()).unwrap();
        hub.sync(&batch()).unwrap();
        assert_eq!(connections.try_iter().count(), 2);
    }

    fn http(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn batch() -> Batch {
        Batch {
            updates: vec![],
            held: held(),
            saves: vec![],
        }
    }

    #[test]
    fn http_sync_posts_batch_with_bearer() {
        let (url, req) = serve(http("200 OK", FIXTURE));
        let reply = HttpHub::new(&url, "tok").sync(&batch()).unwrap();
        assert_eq!(reply, manifest());
        let req = req.recv().unwrap();
        assert!(req.starts_with("POST /api/v1/sync HTTP/1.1\r\n"), "{req}");
        assert!(req
            .to_ascii_lowercase()
            .contains("authorization: bearer tok\r\n"));
        assert!(
            req.to_ascii_lowercase().contains(&format!(
                "user-agent: reader-kobo/{} (kobo ",
                crate::reader_hub::VERSION
            )),
            "{req}"
        );
        assert!(
            req.ends_with(r#"{"updates":[],"held":{"d":"v1"}}"#),
            "{req}"
        );
    }

    #[test]
    fn http_statuses_map_to_hub_errors() {
        for (status, err) in [
            ("401 Unauthorized", HubError::Unauthorized),
            ("403 Forbidden", HubError::Unauthorized),
            ("500 Internal Server Error", HubError::Unreachable),
        ] {
            let (url, _req) = serve(http(status, ""));
            assert_eq!(HttpHub::new(&url, "t").sync(&batch()), Err(err), "{status}");
        }
        let (url, _req) = serve(http("200 OK", &FIXTURE[..FIXTURE.len() / 2]));
        assert_eq!(
            HttpHub::new(&url, "t").sync(&batch()),
            Err(HubError::Incomplete)
        );
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        assert_eq!(
            HttpHub::new(&url, "t").sync(&batch()),
            Err(HubError::NoNetwork)
        );
    }

    #[test]
    fn http_fetch_downloads_or_fails_on_cut_body() {
        let dir = TempDir::new("fetch");
        let dest = dir.join("f.part");

        let (url, req) = serve(http("200 OK", "epub bytes"));
        HttpHub::new(&url, "tok").fetch("v1", &dest).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "epub bytes");
        let req = req.recv().unwrap();
        assert!(
            req.starts_with("GET /api/v1/files/v1 HTTP/1.1\r\n"),
            "{req}"
        );
        assert!(req
            .to_ascii_lowercase()
            .contains("authorization: bearer tok\r\n"));

        let cut =
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhalf".to_vec();
        let (url, _req) = serve(cut);
        assert_eq!(
            HttpHub::new(&url, "t").fetch("v1", &dest),
            Err(HubError::Unreachable)
        );
    }
}
