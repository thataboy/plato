//! What the domain talks to: the server's JSON, the state file, Plato's EPUB engine.
//! Adapters depend on the domain, never on each other.

pub mod epub;
pub mod plato;
pub mod store;
pub mod wire;
