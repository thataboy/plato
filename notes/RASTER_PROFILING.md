# EPUB glyph raster profiling

The default Kobo build keeps a bounded bitmap cache per font. It reuses a
rasterized glyph while the face size and variations are unchanged. The
`uncached-glyphs` feature removes only that cache, for an otherwise identical
comparison build. Both variants preserve the existing EPUB layout cache.

Run `tools/raster-profile/build-kobo.sh` to create
`target/raster-profile/cached` and `target/raster-profile/uncached`.
The builds include `prefetch-profiling`, which logs `raster-page` entries in
`.adds/plato/info.log`. Normal release builds omit the timing code.

For a device comparison, back up `.adds/plato/plato` before installing a
variant. Use the same book, font settings, and page range for each build.
Turn through at least ten consecutive text pages, avoiding chapter boundaries,
and save `info.log` after each run. Match `raster-page offset` values, and
compare the median `render_ms` after the first two pages. The first pages may
be slower while the bitmap cache fills. `glyph_hits` and `glyph_rasters` show
how often FreeType rasterization was avoided. `render_ms` includes pixmap
allocation, glyph drawing, images, and backgrounds; it ends before Kobo panel
submission and physical refresh. Also compare `render-queued` to
`frame-submitted` for perceived page-turn latency.

For host output checks, `epub-raster-profile` renders consecutive pages and
prints a checksum for each. Running it with and without `uncached-glyphs`
should produce identical checksums for matching page offsets.
