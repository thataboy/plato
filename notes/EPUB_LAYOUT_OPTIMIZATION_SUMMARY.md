# EPUB layout performance work

Status: **paused at the user's request** (2026-11-26). This records the investigation, implementation plan, results, and remaining options from the layout-performance discussion. No further optimization is scheduled.

## Why the work started

An earlier Kobo benchmark showed that reading and decompressing an EPUB member took 3.0–7.6 ms, while paginating that member took 1.14–3.33 s in the tested cases. Extracting EPUBs to disk would have saved only a few milliseconds in those measurements. The benchmark measured warm, repeated pagination without screen rendering; it did **not** measure the entire tap-to-visible-page path.

*Our Man in Havana* exposed the distinction. Its first large text file is about 209 KB, and its following text files are about 213 KB and 61 KB. With only one TOC chapter and the then-current chapter-count allowance, opening the saved position could paginate all three large files before drawing the first page. That is why its observed opening delay exceeded the 3.33 s single-file pagination benchmark. The reader also had document construction, rasterization, render-queue, and display costs outside that benchmark.

The initial plan prioritized removing unrelated chapter-count work from first-page display, preventing prefetch from blocking foreground work, caching repeated text shaping, and then considering incremental pagination. The numbered investigation also covered hyphenation, CSS/style resolution, persistent layout caching, and rasterization.

## Numbered points and status

| Point | Proposal | Status and outcome |
| --- | --- | --- |
| 1 | Show the requested page before paginating extra files to count remaining chapter turns. | **Done.** Extra counting runs after page submission in an independent document worker. Counts already available from cached pages are immediate; adjacent turns carry a known count forward or backward immediately. Later work made obsolete lookahead cancellable. |
| 2 | Paginate only enough of an EPUB HTML file to show the requested page, then resume later. | **Not implemented; paused.** The engine paginates a complete spine file on a cache miss. The resumable design would need to preserve recursive layout state and change cache/navigation consumers that assume a complete file. |
| 3 | Reuse shaped text and font metrics. | **Main shaping cache done.** A bounded per-font cache reuses plans for repeated short text. Reusable HarfBuzz buffers, parsed font features, and general metric reuse remain possible but have no measured device payoff yet. |
| 4 | Reduce repeated hyphenation work. | **Conservative part done.** Dictionary break positions are cached, and words without breaks reuse their original shaped plan. Deeper changes remain possible but could change line breaks. |
| 5 | Prevent speculative prefetch from delaying the visible page. | **Mitigated.** Prefetch starts after visible-frame submission and skips an uncached neighboring spine rather than laying it out under the reader's document lock. Further scheduling work remains possible. |
| 6 | Reuse or index CSS styles and metadata. | **Not implemented.** CSS selector matching during layout has not been separately measured on Kobo. Parsing the CSS files themselves was cheap, but that measurement excluded matching during layout. |
| 7 | Retain completed EPUB layout across reopenings and reflows. | **Done.** Complete spine display lists are cached on disk with validation for the book, resources, settings, and layout version. Writes are deferred, and the cache is bounded. The per-book directory now uses the same fingerprint as `.metadata.json`. |
| 8 | Improve page rasterization and other repeated resource work. | **Glyph bitmap cache done.** Repeated glyph rasterization is avoided. Image decoding/dimensions and repeated table measurement remain workload-specific opportunities. |

### Chapter-count follow-up

The default whole-book worker now prioritizes the visible chapter and reuses its results for the rest of the book. See [Background EPUB pagination](LAYOUT_CACHE.md#background-epub-pagination).

The following bounded lookahead behavior applies when `idle-pagination = false`. The setting was renamed to `chapter-endpoint-lookahead-files`, with the old `chapter-page-count-extra-files` key accepted for existing configurations. The default is **3**; `0` disables extra-file pagination. It limits the number of uncached continuation or chapter-boundary files that may be laid out for an exact count, not merely scanned for a TOC endpoint. While the count is pending, the footer may remain blank. A new page or chapter request cancels obsolete worker work; layout checks for cancellation within files, discards incomplete pages, and runs at lower priority on Linux during operations that cannot be interrupted immediately. After testing rapid chapter jumps in *Hyperion* with an empty layout cache, the user reported good responsiveness and no blocking.

### Persistent-cache follow-up

The cache uses the book's byte size and modified timestamp rather than a content checksum. Cache entries also validate layout inputs, including fonts, CSS, geometry, and relevant settings. The per-book directory name now matches the metadata fingerprint, so the key in `.metadata.json` can identify the layout directory. An older path-named cache migrates when its book is opened. Path markers allow deletion, move, or rename to remove cache directories from earlier versions of that book, even when its fingerprint changed. See [LAYOUT_CACHE.md](LAYOUT_CACHE.md) for format and validation details.

## Measured results

These measurements cover different intervals. Layout time, raster time, framebuffer submission, and physical e-ink refresh must not be treated as the same quantity.

| Change | Evidence | Interpretation |
| --- | --- | --- |
| Point 3, shaped-text cache | Four matched *Crown-Shy* chapters took **3.86 s cached versus 6.63 s uncached** in one Kobo profiled run per chapter: 42% less measured layout time, with about 78% fewer actual shaping calls. | Substantial layout improvement on that book; not a full tap-to-page measurement. |
| Point 4, conservative hyphenation reuse | Warm profiled Mac layout of *Crown-Shy* chapter 3 fell from **28.7 to 21.2 ms**; a sampled *Hyperion* file fell from **58.8 to 47.2 ms**. The first five rendered pages had matching locations and pixel hashes. | Positive host result; no isolated Kobo timing was established for point 4. |
| Point 5, deferred prefetch | Legacy *Hyperion* workers spent **3.89 s** and **3.16 s** resolving neighbors; one foreground pixmap request waited **161 ms** for the document lock. The deferred run's longest instrumented lock wait was **0.01 ms**. Ordinary queue-to-framebuffer submission medians were **24 ms deferred** and **26.5 ms legacy** on unmatched pages. | Useful protection against large stalls. The ordinary-turn difference is not a demonstrated tap-to-screen gain; the user noticed no subjective improvement. |
| Point 7, persistent layout cache | *Crown-Shy* chapter 3 opening-to-first-page-submitted fell from **1.61 s cold to 0.50 s cached**. *Havana* fell from **3.67 s cold to 1.44 s**, then **0.91 s**, on cached reopenings. | Large measured reopening benefit. These intervals end at framebuffer submission, before physical refresh. |
| Point 8, glyph bitmap cache | On matched Kobo pages, *Less* raster medians were **114 ms cached versus 166 ms uncached**; *Crown-Shy* was **106 ms versus 161 ms**. | About 52–54 ms and 31–34% less raster time per page. Frame-submission intervals changed little, and the user did not perceive a clear difference. |

The initial Mac CPU sample put roughly two-thirds of samples inside `Font::plan` and its callees, motivating point 3. That was a host sample, not a Kobo timing breakdown. Profiling builds and reproduction notes are in [EPUB_LAYOUT_PROFILING.md](EPUB_LAYOUT_PROFILING.md), [PREFETCH_PROFILING.md](PREFETCH_PROFILING.md), and [RASTER_PROFILING.md](RASTER_PROFILING.md).

### Cold opening and the chapter counter

A cold-open comparison used the same Voyage copy of *Long Island Compromise*
with an empty scratch cache for each run. The host harness opened the book,
handled the initial update and rendered to a pixmap before dispatching any
queued pagination or prefetch event. The test covered the current reader
with whole-book pagination on and off, and the reader at `a2c9b8a` before
whole-book pagination. All three produced the same available counts.

| Source offset | XHTML bytes | First-frame chapter count | Current host open time |
| --- | ---: | --- | ---: |
| 125000 | 49,042 | Unknown, continues in next file | 0.27–0.28 s |
| 205000 | 463,303 | 334 | 2.96 s |
| 628114 | 343,665 | 280 | 2.15–2.39 s |

These times measure `Reader::new` in a Mac debug build. They exclude raster
and physical screen refresh. The last two positions have the next heading
at the beginning of the following file, so laying out the current file
already determines the count. To investigate opening regressions, hold the
source offset and typography constant across versions and measure through
first panel submission separately from the background pass.

## Why point 2 was deferred

The EPUB reader currently calls `ensure_pages` to populate a spine's entire display list before looking up a page. The HTML engine walks nested elements recursively. Its active state includes the current element and child, styles, sibling margin collapse, floats, list position, table widths, page position, and decorations that may be added to a page only after a spanning block finishes. Pausing after one page requires retaining that state and resuming without shifting later page breaks or source offsets. Paragraph breaking also works on a whole paragraph.

A bounded-prefix experiment on a typical *Crown-Shy* chapter produced a first page that matched full pagination pixel for pixel. It did **not** establish correct continuation. The rest of the reader treats a cached spine as complete: navigation, page-end lookup, chapter counts, prefetch, and disk caching would all need to distinguish partial from complete results. A safe first version might yield between completed ordinary blocks and use full layout for complex structures, then compare every resulting page and offset against the current engine. The added complexity is substantial, while the persistent cache has reduced how often a full cold layout is needed.

## Decision and possible future work

Work is stopped for now. If cold openings again become a frequent problem, reconsider point 2 using representative books and a full tap-to-visible-page trace. Before implementing point 6, measure CSS selector matching separately in a typical and a CSS-heavy EPUB; only proceed if it is a meaningful share of cold layout time. Remaining metric, image, table, hyphenation, and prefetch changes have uncertain or workload-specific benefit relative to their complexity. There is no current commitment to implement them.

## Relevant commits and device state

- `9450ed0`: exact bounded chapter-turn counting; its synchronous extra layout exposed the opening delay.
- `29cd957`: deferred chapter-turn counting and immediate page display (point 1).
- `5172ff7`: short-text shaping-plan cache (point 3).
- `6625262`, `f612f88`: optional layout profiling in the main Kobo binary.
- `ff3c971`: conservative hyphenation reuse (point 4).
- `e284967`: prefetch after visible submission (point 5).
- `6a8fd5c`: persistent EPUB layout cache (point 7).
- `45cac68`: glyph bitmap cache (part of point 8).
- `af4ff65`: cancellable chapter lookahead, renamed setting, and metadata-key layout directories.

The final Kobo and Kindle Voyage binaries from this thread include `af4ff65`. Both were copied to their mounted devices with prior binaries backed up and checksums verified. The Kindle build and package passed host validation; this thread did not record a post-install Kindle reading test for the final build.
