# EPUB layout cache

Plato saves complete EPUB spine display lists, including shaped glyph plans and
chapter anchors, under the library's hidden `.layout-cache` directory. A cache
hit skips HTML layout when the book is reopened or the same layout settings are
selected again after reflow. The current spine remains in memory for reading;
compression and disk writes run on a bounded background worker after the
visible frame has been submitted.

Each entry is checked against the book's byte size and modified timestamp,
the spine identity, page dimensions, DPI, font size and family, margins, line
height, alignment, line-breaking settings, document CSS preferences, extra CSS,
the size and modified timestamp of local CSS and font files, the Plato version,
and `CACHE_FORMAT` in `crates/core/src/document/epub/cache.rs`. Increment that
format constant when a layout change would alter saved display lists without
changing the other inputs. A corrupt or mismatched entry is treated as a miss.
Cache writes use a temporary file and atomic rename. The on-disk cache is
pruned to the smaller of 512 MiB and 33% of the space available on the
library filesystem when the scan starts. The writer scans after the idle
pass completes and on reader close or suspend if writes remain unpruned.
It skips new entries when less than 40 MiB is available. The limit can be
temporarily exceeded while a book is open. Chapter lookahead waits for queue
capacity, while foreground submissions remain nonblocking. Deleting, moving, or renaming a book in Plato removes its
old cache directory.

The main Kobo binary built with `prefetch-profiling` logs `open-start`,
`open-ready`, `layout-cache-miss`, `layout-cache-hit`, `layout-cache-built`, and
`layout-cache-written` as `PREFETCH_PROFILE` lines in `.adds/plato/info.log`.
For a cold opening, `layout-cache-built layout_ms` records full pagination.
On the next opening with the same settings, `layout-cache-hit read_ms` records
cache lookup and decompression. `open-ready open_ms` includes the rest of
reader construction. The existing deferred-build log provides a reference for
render queue and framebuffer submission timings, but it does not time the
earlier book-opening work from the tap.

## Idle EPUB pagination

The reader setting `idle-pagination` defaults to true. Set it to false in
`[reader]` to disable the full-book pass independently of
`chapter-endpoint-lookahead-files`. After the visible page is submitted and
any requested chapter count finishes, the low-priority chapter worker waits
three seconds. A new navigation request interrupts the wait or cancels the
pass cooperatively. An ongoing parse or cache write can still finish.
Closing or suspending the reader drops the worker.

The pass opens its own EPUB with the reader's layout settings. It proceeds
forward from the next spine file, wraps around and checks the current file
last. It skips paths already present for that layout. Normal cache reads
still validate each entry. Each new display list is written synchronously
on the worker and released before the next file. The worker remembers a
completed pass for the current layout. Reopening a book checks disk again.
The usual cache size limit applies. This phase builds no book-wide page index.

On the Voyage the chapter worker releases its document after each count.
Before opening an idle document and before each missing file, it checks
MemAvailable (or MemFree on older kernels). It defers work below 16 MiB
plus 16 times the uncompressed XHTML size. This heuristic leaves room for
the Kindle framework. A subsequent page change retries the pass. Very large
files may still require foreground layout. The check cannot guarantee peak
memory usage during parsing or image decoding.

Build with `--features idle-pagination-profiling` for these records in Kobo
`.adds/plato/info.log` or Voyage `plato-diagnostics/reader-*.txt`.

- `EPUB_IDLE` logs each pass and each newly written spine file. The summary
  includes elapsed wall time, worker thread CPU time, time spent writing
  (including compression and writer lock waits), newly cached pages and compressed
  bytes. Cancelled passes include time spent on unfinished work.
  `rss_kib` samples process-wide resident memory on Linux. It is zero if
  unavailable and can include unrelated allocations. Free and available RAM
  are system-wide samples. Zero available RAM can indicate an older kernel
  without MemAvailable.
- `EPUB_WRITE` splits serialization and compression from file operations
  in microseconds for all writers. File timing includes metadata and rename,
  with no forced sync. `EPUB_PRUNE` reports scan time and byte totals.
- `EPUB_COUNT` measures chapter lookahead separately.
- `EPUB_LAYOUT` records disk hits (including loading-indicator checks)
  and foreground builds. `EPUB_PIXMAP` logs document lock and raster times.
  `EPUB_PREP` splits time before reader update from preparing the frame,
  including the requested refresh mode. Protected refreshes log panel waits.
- `EPUB_NAV` times opening or navigating until a queued event runs after
  frame submission. Queue delays are included. This does not measure panel
  completion. The page field is a source offset.

The profiling build shows elapsed time since opening or the latest layout
change and cumulative idle worker time for the current session. The latter
includes interrupted passes and excludes the three-second waits, chapter
lookahead and final asynchronous pruning. `EPUB_COMPLETE` reports both.
If the idle worker wrote no files the toast reads “Book already paginated”.
Cancelled or failed passes do not trigger a toast.
