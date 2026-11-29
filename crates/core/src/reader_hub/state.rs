//! The client's persisted sync state.

use super::wire::{Manifest, Position, State, Update};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub const STATE_FILE: &str = ".reader-hub-state.json";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ClientState {
    pub queue: Vec<Update>,
    pub docs: BTreeMap<String, DocState>,
    pub tokens: BTreeMap<String, i64>,
    pub manifest: Option<Manifest>,
    pub last_sync: Option<SyncOutcome>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocState {
    pub adopted: Option<State>,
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

impl ClientState {
    /// The default state when the file is missing or unreadable.
    pub fn load(path: &Path) -> ClientState {
        let Ok(bytes) = fs::read(path) else {
            return ClientState::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!(
                "reader-hub: ignoring unreadable state file {}: {}",
                path.display(),
                e
            );
            ClientState::default()
        })
    }

    /// Writes to a synced temporary file then renames it over `path`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let write = || -> io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&serde_json::to_vec(self)?)?;
            f.sync_all()?;
            fs::rename(&tmp, path)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_save_is_atomic() {
        let dir = std::env::temp_dir().join(format!("reader-hub-state-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STATE_FILE);

        let mut s = ClientState::default();
        s.tokens.insert("t".into(), 1);
        s.last_sync = Some(SyncOutcome {
            at: "2026-11-29T10:00:00+01:00".into(),
            result: SyncResult::Offline,
        });
        s.save(&path).unwrap();
        assert_eq!(ClientState::load(&path), s);
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "tmp")
            })
            .count();
        assert_eq!(leftovers, 0);

        fs::write(&path, "{\"queue\": [").unwrap();
        assert_eq!(ClientState::load(&path), ClientState::default());
        fs::remove_dir_all(&dir).unwrap();
    }
}
