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
pruned to 256 MiB. Deleting, moving, or renaming a book in Plato removes its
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
