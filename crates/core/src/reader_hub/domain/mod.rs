//! Sync rules, independent of the server's JSON, the state file and Plato.

pub mod adopt;
pub mod ports;
pub mod queue;
pub mod types;
pub mod update;

/// The flat name of a document's file in the library directory.
pub fn file_name(id: &str, version: &str) -> String {
    format!("{}-{}.epub", id, version.get(..12).unwrap_or(version))
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::types::*;
    use std::collections::BTreeMap;

    pub(crate) fn pos(fraction: f64) -> Position {
        Position {
            format: 1,
            file: "v1".into(),
            spine: 0,
            fraction,
            approximate: true,
        }
    }

    pub(crate) fn server_state(
        cycle: i64,
        status: &str,
        fraction: f64,
        rev: i64,
        write: &str,
    ) -> ServerState {
        ServerState {
            cycle,
            status: status.into(),
            position: pos(fraction),
            position_rev: rev,
            position_write_id: write.into(),
        }
    }

    pub(crate) fn doc(id: &str, state: ServerState) -> ServerDoc {
        ServerDoc {
            id: id.into(),
            source: "readeck".into(),
            title: id.into(),
            site: String::new(),
            lang: "en".into(),
            description: String::new(),
            authors: vec![],
            labels: vec![],
            added_at: "2026-11-01T10:00:00Z".into(),
            file: "v1".into(),
            file_size: 1,
            series: String::new(),
            series_index: 0.0,
            state,
            ranks: BTreeMap::new(),
        }
    }

    pub(crate) fn manifest(docs: Vec<ServerDoc>) -> Reply {
        Reply {
            libraries: vec![],
            groups: vec![],
            documents: docs,
            tokens: BTreeMap::new(),
            saves: vec![],
        }
    }

    /// A client that adopted `adopted` for doc "d", reading at 10 %.
    pub(crate) fn client(adopted: ServerState) -> ClientState {
        let mut s = ClientState::default();
        s.docs.insert(
            "d".into(),
            DocState {
                adopted: Some(adopted),
                last_write_id: String::new(),
                local: LocalSnapshot {
                    status: LocalStatus::Reading,
                    position: Some(pos(0.1)),
                },
                pending_cycle_token: None,
            },
        );
        s
    }

    pub(crate) fn reading() -> ClientState {
        client(server_state(1, "reading", 0.1, 3, "w0"))
    }

    pub(crate) fn local(status: LocalStatus, fraction: Option<f64>) -> Vec<LocalDoc> {
        vec![LocalDoc {
            id: "d".into(),
            status,
            position: fraction.map(pos),
        }]
    }

    pub(crate) fn held() -> BTreeMap<String, String> {
        BTreeMap::from([("d".to_string(), "v1".to_string())])
    }

    pub(crate) fn ids(s: &ClientState) -> Vec<String> {
        s.queue.iter().map(|u| u.id.clone()).collect()
    }
}
