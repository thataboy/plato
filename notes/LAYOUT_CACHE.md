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
The key includes the selected font family and search path. Choosing the
built-in Libertinus Serif restores the same default font loader and implicit
family key used on first open, in search and in the pagination worker.
Changing installed font files or the Plato version does not invalidate
layouts automatically.

For a release that changes layout, create an empty `INVALIDATE_LAYOUT_CACHE`
at the repository root before running `./dist.sh` or
`tools/kindle-build/package-reader.sh`. Both scripts include it beside the
executable. Remove the source marker after packaging. For a Kobo bundle,
regenerate `dist` first because `bundle.sh` reuses it when present.

At launch, including after USB sharing, Plato checks the executable directory
and the USB volume root (`/mnt/onboard` on Kobo or `/mnt/us` on Voyage).
A marker clears `.layout-cache` in each configured library before a book
can resume. Absent libraries are skipped. If cleanup fails, Plato logs the
error and keeps the marker for a retry. After successful cleanup it removes
the marker from both locations if present.

Increment `CACHE_FORMAT` in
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

The writer checks for pending maintenance when a background pass ends
and on reader close or suspend. It scans the library only after writing
display lists or indexes, or when a write hits the free-space reserve.
Updating opening and selection times alone skips this scan. Limits may be
exceeded temporarily during a pass. New spine writes require 40 MiB of free space. Chapter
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

The reader setting `idle-pagination` defaults to true. When a matching
complete index exists, the reader skips the background pass entirely.
A missing or corrupt display list is rebuilt when the reader visits that
file. An absent, corrupt, outdated or count-only index still triggers a pass.

After the first page submission for an unindexed layout, a single low-priority
worker opens its own document and starts with the visible file. It joins any queued foreground write and uses the
cached header when possible. It then works forward, wrapping around at the
end of the spine. Each new display list is written and released before
moving on. Foreground navigation never waits for a reservation. If the
reader needs a file still being processed, it can lay it out independently.

The worker keeps file-relative heading positions, counts and the set of
unfinished files. A link to the beginning of a file can end a chapter before
that file is paginated. An interior link requires its rendered heading screen.
Once all files needed for the visible chapter are accounted for, the worker
sends the count to the reader and continues the same pass. It checks the
latest reading position between files. A jump changes the next unfinished
file to visit without cancelling work. The reader rejects count events for
an obsolete page or generation.

Reflow, closing the book, suspend and USB sharing cancel the pass cooperatively.
An ongoing parse or write can still finish. Transient I/O errors allow up to
three retries, after delays of 10, 20 and 40 seconds. A low-space failure
allows one retry after 10 seconds to give pruning a chance to free space.
Permanent errors such as malformed input, oversized cache entries or denied
access stop the pass immediately. The log records retries and the reason for
stopping. Navigation alone does not restart the failed pass. Reopening the
book or changing the layout allows a new pass to reuse completed files.

Setting `idle-pagination = false` selects the separate bounded chapter worker
instead. Only this mode applies `chapter-endpoint-lookahead-files` or cancels
lookahead on navigation. The Voyage releases the lookahead document after
each count. Neither mode gates pagination on free memory.

A complete pass publishes a layout-specific `.counts` file by atomic rename.
It contains the layout key ID, a 32-bit page count per spine, a fingerprint
of the effective TOC targets, sorted unique chapter start screens and a
checksum. Counts from older indexes or a changed TOC remain immediately
usable. The next pass fills in chapter starts. File-level links start on the
first screen. For fragments and other interior positions, the worker uses
the corresponding display list to locate the heading. If the index is
missing or damaged, the worker can recover counts from just the headers
of cached files that have no interior targets.

The reader sums counts from the end of the spine once. A binary search
finds the next heading after the visible screen. Neither that heading's
screen nor the current screen contributes to remaining chapter turns. The
last chapter runs to the end of the book. If a TOC fragment in a spine file
cannot be resolved, the worker keeps the book counts and omits the
persisted chapter starts. Local counts can still be shown when known. Synthetic locations still drive
navigation.

Full-text EPUB search opens an independent document with the pagination
worker's layout settings and cache root. It reads cached display lists and
lays out misses locally without queuing writes. The scan releases the
previous file's display list and anchors when it moves to another file.
The search thread runs at reduced priority on Linux and skips the per-page
delay used by the shared-document fallback.

The default is `book-turns = false` under `[reader.progress-bar]`, with a
per-book override in reading state only when the value differs. The mini
progress bar accepts scope changes even before counts are available. It shows
`-- ➤` or `--- ◆` until it has a count for the selected scope.
When a new count arrives in chapter mode the mini bar displays book turns
for eight seconds. The preview is scoped to that reader and pass. It leaves
the persisted scope unchanged and skips counts already available on open.
