# EPUB layout cache

Plato saves complete EPUB spine display lists, including shaped glyph plans and
chapter anchors, under the library's hidden `.layout-cache` directory. A cache
hit skips HTML layout when the book is reopened or the same layout settings are
selected again after reflow. The current spine remains in memory for reading;
compression and disk writes run on a bounded background worker after the
visible frame has been submitted.

Each entry is checked against the book's byte size and modified timestamp,
the spine identity, page dimensions, DPI, font size and family, margins, line
height, alignment, line-breaking settings, document CSS preferences and
the parsed CSS tweaks after placeholder substitution. The key includes the
size and modification time of `css/epub.css` and `css/epub-user.css`.
The font family and search path are keyed. Changing installed font files
or the Plato version no longer invalidates layouts automatically.

For releases that change layout, include a release note asking users to
clear the library’s `.layout-cache`. Increment `CACHE_FORMAT` in
`crates/core/src/document/epub/cache.rs` for incompatible on-disk changes.
A corrupt or mismatched entry is treated as a miss. Cache writes use a
temporary file and atomic rename.

## Retention

The cache writer records each foreground open and layout selection in the
book’s `.recent` file. The file stores the last open and up to five layout
IDs with selection times in microseconds. Background reads and late writes
do not promote a layout. For legacy caches without a history, pruning uses
the newest cache file timestamp as an estimate.

Pruning keeps the last five layouts of each book, including partially
paginated layouts. It removes all spine files and the count index together
for a discarded layout. If the remaining cache exceeds the smaller of
512 MiB and 33% of free library space at scan time, the writer evicts whole
books in order of last opening, oldest first.

The writer scans after the background pass completes and on reader close
or suspend if writes remain unpruned. Limits may be exceeded temporarily
during a pass. New spine writes require 40 MiB of free space. Chapter
lookahead waits for queue capacity while foreground submissions remain
nonblocking. Deleting, moving or renaming a book in Plato removes its old
cache directory.

The main Kobo binary built with `prefetch-profiling` logs `open-start`,
`open-ready`, `layout-cache-miss`, `layout-cache-hit`, `layout-cache-built`, and
`layout-cache-written` as `PREFETCH_PROFILE` lines in `.adds/plato/info.log`.
For a cold opening, `layout-cache-built layout_ms` records full pagination.
On the next opening with the same settings, `layout-cache-hit read_ms` records
cache lookup and decompression. `open-ready open_ms` includes the rest of
reader construction. The existing deferred-build log provides a reference for
render queue and framebuffer submission timings, but it does not time the
earlier book-opening work from the tap.

## Background EPUB pagination

The reader setting `idle-pagination` defaults to true. Set it to false in
`[reader]` to disable the full-book pass independently of
`chapter-endpoint-lookahead-files`. The pass starts immediately after the
first page submission for a layout. Navigation can cancel chapter lookahead
but leaves the independent book worker running.
Reflow, closing the book, suspend and USB sharing cancel the pass cooperatively.
An ongoing parse or write can still finish. Failed passes retry after 10 seconds,
doubling the delay up to two minutes. The worker checks disk on each attempt.

Each worker has its own document. For a given book, layout and spine, one
background worker reserves the cache path through the final rename. The other
waits for publication or cancellation, then checks the cache again. Foreground
navigation never waits on a reservation. If it needs the same missing file
immediately, it can lay it out independently. The writer skips duplicate saves.

The book worker starts with the next spine file, wraps around and checks
the current file last. It writes each new display list synchronously and
releases it before the next file. The
Voyage releases the lookahead document after each count. Neither launch
mode gates pagination on free memory. The Voyage kernel lacks MemAvailable,
and low MemFree alone caused unnecessary deferrals.

A complete pass publishes a layout-specific `.counts` file by atomic rename.
It contains the layout key ID, a 32-bit page count per spine and a checksum.
If this file is missing or damaged the pass reads counts from the headers of
existing display lists. A valid index can outlive individual display lists,
which are checked and rebuilt separately. The reader sums counts from the end
of the spine once, then subtracts the current screen and earlier screens in
its file to display remaining turns. Synthetic locations still drive navigation.
The default is `book-turns = false` under `[reader.progress-bar]`, with a
per-book override in reading state only when the value differs. The mini
progress bar accepts scope changes even before counts are available. It shows
`-- ➤` or `--- ◆` until it has a count for the selected scope.
When a new count arrives in chapter mode the mini bar displays book turns
for three seconds. The preview is scoped to that reader and pass. It leaves
the persisted scope unchanged and skips counts already available on open.
