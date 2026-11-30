//! The client state, persisted as a JSON file.

use crate::reader_hub::domain::ports::StateStore;
use crate::reader_hub::domain::types::ClientState;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

pub const STATE_FILE: &str = ".reader-hub-state.json";

pub struct JsonFileStore {
    pub path: PathBuf,
}

impl StateStore for JsonFileStore {
    /// The default state when the file is missing or unreadable; an unreadable file is kept
    /// aside as `<name>.bad`, not overwritten by the next save.
    fn load(&self) -> ClientState {
        let Ok(bytes) = fs::read(&self.path) else {
            return ClientState::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            let mut bad = self.path.as_os_str().to_owned();
            bad.push(".bad");
            eprintln!(
                "reader-hub: unreadable state file {} ({}), moved to {}",
                self.path.display(),
                e,
                bad.to_string_lossy()
            );
            if let Err(e) = fs::rename(&self.path, &bad) {
                eprintln!("reader-hub: can't move it: {}", e);
            }
            ClientState::default()
        })
    }

    /// Writes to a synced temporary file then renames it over the state file.
    fn save(&self, state: &ClientState) -> io::Result<()> {
        let mut tmp = self.path.as_os_str().to_owned();
        tmp.push(".tmp");
        let write = || -> io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&serde_json::to_vec(state)?)?;
            f.sync_all()?;
            fs::rename(&tmp, &self.path)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_hub::domain::types::{SaveRequest, SyncOutcome, SyncResult};
    use crate::reader_hub::test_support::TempDir;

    #[test]
    fn state_save_is_atomic() {
        let dir = TempDir::new("state");
        let store = JsonFileStore {
            path: dir.join(STATE_FILE),
        };

        let mut s = ClientState::default();
        s.tokens.insert("t".into(), 1);
        s.saves.push(SaveRequest {
            id: "s".into(),
            url: "https://a.example/".into(),
        });
        s.last_sync = Some(SyncOutcome {
            at: "2026-11-29T10:00:00+01:00".into(),
            result: SyncResult::Offline,
        });
        store.save(&s).unwrap();
        assert_eq!(store.load(), s);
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

        fs::write(&store.path, "{\"queue\": [").unwrap();
        assert_eq!(store.load(), ClientState::default());
        assert!(!store.path.exists());
        assert_eq!(
            fs::read_to_string(dir.join(format!("{STATE_FILE}.bad"))).unwrap(),
            "{\"queue\": ["
        );
    }
}
