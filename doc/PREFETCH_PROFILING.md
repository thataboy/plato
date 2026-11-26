# Reader prefetch profiling

`prefetch-profiling` compiles low-volume `tracing` events into the main Kobo
binary. The normal release build leaves them out. The Kobo launcher appends
`PREFETCH_PROFILE` lines to `.adds/plato/info.log` while Plato runs normally.

Build the two instrumented variants with
`tools/prefetch-profile/build-kobo.sh`. They are
`target/prefetch-profile/deferred` (the new behavior) and
`target/prefetch-profile/legacy` (the old pre-render workers, enabled only by
the `legacy-prefetch` profiling feature). Back up the device's `.adds/plato/plato`
before installing either one. Open the same EPUB and turn through the same file
boundaries in each version; keep a copy of `info.log` between runs.

Each line has a monotonic `t_ms`, reader ID, and update generation. For a
generation, compare `render-queued`, `render-start`, `render-done`, and
the next `frame-submitted`. `after-submit` shows when the event loop next
handles the queued prefetch request. `foreground-lock` reports time spent waiting for the document
at the visible pixmap, chapter, and bottom-bar paths. `resolved` and
`pixmap-ready` show speculative work after the page submission. The legacy
variant emits `legacy-resolved` with document-lock wait and resolution time.
These events measure software scheduling and render submission; they do not
measure when e-ink particles finish updating.

In the new variant, EPUB prefetch can use an already paginated spine, but never
starts layout of a missing neighboring spine on the reader's shared document.
An actual turn into that spine will perform its pagination in the foreground.
