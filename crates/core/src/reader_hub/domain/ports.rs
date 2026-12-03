//! What the domain needs from the outside world.

use super::types::{Batch, ClientState, Reply};
use super::update::{Offer, UpdateError};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubError {
    /// The connection could not be made at all (DNS, no route, refused).
    NoNetwork,
    /// The server did not answer properly: timeout, non-2xx, cut body.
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

/// What a download wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// reader-hub's bridge to reader-kobo's releases.
pub trait Firmware {
    /// The latest release for this device; None if there is none.
    fn latest(&self) -> Result<Option<Offer>, UpdateError>;
    /// Downloads the package of `offer` to `dest`; `progress` gets the bytes written so far.
    fn download(&self, offer: &Offer, dest: &Path, progress: &mut dyn FnMut(u64)) -> Result<Downloaded, UpdateError>;
}
