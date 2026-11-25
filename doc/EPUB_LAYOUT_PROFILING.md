# EPUB layout profiling

`layout-profiling` adds `tracing` spans for spine layout, HTML layout, text
planning, actual shaping, paragraph preparation, placement, and hyphenation.
Without the feature, the spans and the optional `tracing` dependency are absent.
`uncached-shaping` compiles out the point-3 plan cache. Both profiled variants
use the same spans and settings.

Build the two Kobo diagnostics with `tools/epub-layout-profile/build-kobo.sh`.
The binaries are `target/epub-layout-profile/cached` and `uncached`. Run each
from Plato's resource directory on the Kobo with the same JSON case manifest:

```sh
LD_LIBRARY_PATH=libs ./cached cases.json 7 > cached.tsv
LD_LIBRARY_PATH=libs ./uncached cases.json 7 > uncached.tsv
```

The manifest is an array of objects with `name`, absolute EPUB `book` path,
and archive `member` path. Each round opens a fresh document, applies the same
1264×1680, 300 DPI layout settings, and resolves that member. Round 0 includes
one-time process warming; compare rounds 1–6. Interleave the two variants across
runs to reduce temperature and cache bias. `total_ms` starts immediately before
location resolution and includes the full spine layout. Stage times are nested:
do not add `shape_ms`, `plan_ms`, and `engine_ms` together.

`python3 tools/epub-layout-profile/summarize.py cached.tsv uncached.tsv`
reports warm medians and verifies that both variants made the same number of
font-plan requests. Profiling adds overhead to both variants; these numbers are
for relative comparison, not uninstrumented tap-to-display latency. The tool
does not measure page rasterization or e-ink refresh. It does not alter the
installed Plato binary.
