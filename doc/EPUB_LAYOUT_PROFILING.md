# EPUB layout profiling in Plato

The normal Kobo build (`./build.sh`) has no layout timing code. The optional
`layout-profiling` feature compiles `tracing` spans and a collector into the
main `plato` binary. `uncached-shaping` also compiles out the point-3 shaping
cache, leaving the same timing collector in place.

Build both profiled versions with:

```sh
tools/epub-layout-profile/build-kobo.sh
```

This produces `target/epub-layout-profile/plato-cached` and
`target/epub-layout-profile/plato-uncached`. Each is a complete Plato app. To
test one version, back up the Kobo's `.adds/plato/plato` file, then copy the
chosen binary over it. Start Plato normally from its launcher. No terminal or
JSON manifest is needed on the Kobo.

Open the same typical EPUB and chapter in each version. Each completed spine
layout writes a `LAYOUT_PROFILE` line to `.adds/plato/info.log`, including the
spine path, `variant`, total `spine_ms`, nested `engine_ms`, `plan_ms`,
`shape_ms`, and call counts. The launcher appends to this log, so keep a copy
after each version before installing the next. Compare matching spine paths;
opening the same chapter a few times in each version helps reduce noise.
The reported stage times overlap and must not be added together. E-ink refresh
is outside `spine_ms`.

For release, build without `layout-profiling`. The spans, collector, and
optional `tracing` dependency are then compiled out.

The older `plato-core` diagnostic example remains available for isolated,
repeatable measurements. It uses a JSON case manifest and the
`tools/epub-layout-profile/summarize.py` script; it does not run the reader UI.
