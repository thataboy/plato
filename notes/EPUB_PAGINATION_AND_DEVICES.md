# EPUB pagination and device handoff

This work covers the Kobo Libra 2 and Kindle Voyage. The [manual](../doc/MANUAL.md)
describes reader controls. Implementation details live in [Layout cache](LAYOUT_CACHE.md),
[EPUB layout optimization](EPUB_LAYOUT_OPTIMIZATION_SUMMARY.md) and the
[Voyage port notes](KINDLE_VOYAGE_PORT.md).

## Opening a book

The foreground reader lays out the current XHTML file on a cache miss. Once
the first frame has been submitted, a single worker starts at the visible
file, finds the next chapter boundary, publishes the chapter count as soon
as possible and continues around the spine. It reuses completed layouts and
waits for pending foreground writes. Navigation updates the priority between
files. The reader can lay out a file itself if it gets there first.

Whole-book pagination is on by default (`idle-pagination = true`). There is
no idle delay, free-memory threshold or fixed lookahead in this mode. Turning
it off selects bounded chapter lookahead. Closing the reader, changing layout,
sleeping and sharing USB storage cancel background work. Completed files
survive cancellation. Transient failures get bounded retries.

The worker releases each file after use. A complete `.counts` index records
screen counts and the rendered positions of distinct chapter starts. It
lets the reader skip a new pass on reopen. Older count-only indexes can
supply book totals while the worker fills in chapter information. Search
uses its own document, reads cached layouts and releases them as it goes.
Search misses stay local to the search.

## Location and progress

- EPUB locations (ℓ) use 2,048 uncompressed source bytes per unit, including
  markup. They stay stable across reflow. The status bar shows tenths for
  the current location and a rounded integer total. TOC entries also show
  locations. Fixed-page documents retain page numbers.
- Remaining turns depend on the current layout. The mini bar defaults to
  chapter (➤). Tap to switch to book (◆) or back, even while the count is
  pending. Hold to set the default. Only per-book differences are saved.
  Pending values appear as `-- ➤` and `--- ◆`.
- In chapter mode, finishing a new pass previews the book count for eight
  seconds. A cached count on open skips the preview. There is no toast.

## Cache lifetime and releases

The cache keeps the five most recently selected layouts per book, including
partial sets. Maintenance runs after writes have accumulated and evicts
whole books by oldest foreground open when over the smaller of 512 MiB
and 33% of free space. Background reads do not change recency.

Reflow can require another full pass. Returning to a retained layout reuses
it. The key includes parsed CSS tweaks and external stylesheet sizes and
timestamps. Replacing installed fonts or upgrading Plato does not by itself
invalidate layouts. Clear caches after changing font files. For releases
that affect layout, package `INVALIDATE_LAYOUT_CACHE` beside the executable
or place it at the USB root. Startup clears configured library layout caches
before resuming and removes the marker on success. See [packaging and
retention](LAYOUT_CACHE.md) for details.

## Device changes

- **Libra 2** (`a2c9b8a`). Prepare inverted full updates before blanking
  the light. Protect both submission and completion. A stalled driver can
  release the light after observed panel activity ends. A timeout alone
  cannot safely distinguish a late refresh from a finished one. Buffer
  reuse still waits for the driver. The reported multi-second dark periods
  stopped during device testing.
- **Voyage** (`a851665`). Standalone KUAL launch frees memory by stopping
  the Kindle framework. The framework launch remains available. Tests
  covered PagePress, light, rotation, inversion, screensaver, idle sleep,
  resume and restoring the framework on quit.
- **Voyage USB**. Both cable and menu entry keep the confirmation lit,
  show Shared and blank the light on export. The supervisor waits for
  storage to return before restarting Plato. Eject worked with short and
  long transfers and with the cable left attached. Restart picks up new
  settings, fonts and the executable. Relaunch through KUAL for launcher
  or Lua changes. See the [Voyage launcher guide](../tools/kindle-build/README.md).

## Verification and remaining work

Background pagination and navigation were exercised together on both
devices. Voyage tests also covered large books, repeated reflows and warm
reopens. Regression tests cover index recovery, chapter boundaries,
search, retention and one-shot invalidation. The launcher suite simulates
executable, settings and font replacement during USB sharing. Release
builds leave profiling features off and retain failure reports.

**Incremental layout within one XHTML file remains deferred.** In cold
opens of *Long Island Compromise*, the count was already known for some
long chapters before background work ran. At those positions the next
heading began the following file. Computing the visible file alone supplied
the answer. The same behavior occurred before whole-book pagination.
See the [controlled comparison](EPUB_LAYOUT_OPTIMIZATION_SUMMARY.md#cold-opening-and-the-chapter-counter).
Resuming layout mid-file would require preserving layout state and keeping
partial results out of complete-file caches. Compare every screen and
source offset against full layout before changing that contract.
