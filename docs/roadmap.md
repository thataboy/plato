# reader-kobo roadmap

Work considered for later, not scheduled.

## A more idiomatic Rust rewrite of the Plato base

reader-kobo stays close to Plato (and to thataboy's fork) so upstream changes can still be merged in.
Depending on how both evolve, we may later push towards a rewrite with more idiomatic Rust
refactoring, accepting a larger divergence from upstream.

Seen while building the Wi-Fi manager (December 2026):

- Views address their children by index (`TopBar` uses `child_mut(4)`, `children[2]`, …): inserting a
  widget shifts every index, and the compiler can't catch a wrong one.
- Settings and state are shared through one large mutable `Context`, and much of the hardware
  control (Wi-Fi scripts, suspend, frontlight) lives inline in `crates/plato/src/app.rs`'s event loop.

Decide first: whether upstream merges are still worth their cost.
