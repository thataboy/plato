//! What the domain needs from the outside world.

use super::types::{Batch, ClientState, Reply};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubError {
    Unreachable,
    Unauthorized,
    /// The reply was truncated, partial or malformed.
    Incomplete,
}

/// The reader-hub server.
pub trait Hub {
    fn sync(&self, batch: &Batch) -> Result<Reply, HubError>;
    /// Downloads the file `version` to `dest`.
    fn fetch(&self, version: &str, dest: &Path) -> Result<(), HubError>;
}

/// Where the client state persists between syncs.
pub trait StateStore {
    /// The default state when nothing readable is stored.
    fn load(&self) -> ClientState;
    fn save(&self, state: &ClientState) -> io::Result<()>;
}
