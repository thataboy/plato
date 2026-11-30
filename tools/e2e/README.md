# End-to-end scenarios

Readeck, reader-hub and reader-kobo (the emulator built from this working tree), all real. Run by
hand, not in CI.

```sh
tools/e2e/run.py                         # every scenario, in order
tools/e2e/run.py offline added_elsewhere # some of them
tools/e2e/run.py --keep first_sync       # leave the stack and the emulator running afterwards
```

Needs what `tools/dev-env.sh` sets up for the emulator, plus what reader-hub's
[`dev/stack`](https://github.com/Crocmagnon/reader-hub/tree/main/dev/stack) needs (`go`, `curl`,
`python3`). The reader-hub clone is `$READER_HUB_DIR`, by default
`~/Projects/github.com/Crocmagnon/reader-hub`; its stack runs as it is in that clone.

One run, about 45 s:

1. `dev/stack/up.sh`: articles, Readeck and reader-hub on free local ports.
2. `target/e2e/Settings.toml` with only the `[reader-hub]` section, its library in
   `target/e2e/library/` (emptied first). `Settings.toml` at the root becomes a link to it; an
   existing one is kept in `target/e2e/Settings.toml.orig` and put back at the end.
3. `tools/emu-start.sh`, then the scenarios, a screenshot after each step in
   `target/e2e/shots/<scenario>/`.
4. The emulator and the stack are stopped, `Settings.toml` restored. The first failed assertion
   stops the run with a non-zero exit (and a `failure` screenshot).

Assertions read `tools/emu state` (the current view, its titles or document page, the status
line), the client's state file (`.reader-hub-state.json`: when the last sync happened and how it
ended) and Readeck's API. Never pixels. Waits are bounded polls; the only fixed pause (0.5 s) lets
a menu open or close, since menus are not in `state`. Taps use fixed coordinates of the Kobo
Libra H2O home view (top of `run.py`).

## Scenarios

Each one runs alone too: every run starts from a fresh stack, three articles listed.

| Scenario | Proves |
|---|---|
| `first_sync` | At start, the status line reads "Synchronisé à …", the library has a "Readeck" directory (next to the stack's Flux and Livres) and lists the titles Readeck has unarchived, among others. |
| `read_then_close` | Opening "The Keeper of the Northern Light", paging twice and going back home gives Readeck a `read_progress` > 0. (Orchard, listed first, is only two pages long.) |
| `finish_archives` | Paging past the last page of Orchard returns to the list; Readeck archives it; after "Synchroniser" it is listed once less. |
| `mark_new_from_menu` | Long press on Keeper (read first if it has no progress) → Mark As → New: the sync ends `Ok`, the status line says "Synchronisé à …", it is still listed and Readeck's `read_progress` is 0. |
| `archived_elsewhere` | Archiving Clockmaker through Readeck's API, then status line → "Synchroniser", removes Readeck's copy from the list (Miniflux serves the same title). reader-hub polls Readeck every 2 s, so this syncs until it is gone (at most 10 times). |
| `added_elsewhere` | A new bookmark (a copy of Orchard under another URL) added through Readeck's API appears in the list after "Synchroniser" (same retry). |
| `offline` | With reader-hub stopped, "Synchroniser" shows "Serveur injoignable" and the list is unchanged; restarted (and recorded in `run/env` for `down.sh`), the next sync shows "Synchronisé à …". |

## `tools/emu state`

```
$ tools/emu state
ok {"dirs":["Flux","Livres","Readeck"],"status":"Synchronisé à 22 h 44","titles":["Notes from an Abandoned Orchard", …],"view":"home"}
ok {"page":876,"pages":3360,"path":"b5310f4b…-a3a094a5ad0b.epub","status":"Synchronisé à 22 h 44","view":"reader"}
```

`view` is `home`, `reader` or `other`. `page` and `pages` are Plato's: byte offsets for EPUBs.
