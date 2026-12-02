# reader-kobo: Kobo client design

## Intent

reader-kobo is the Kobo client of [reader-hub](https://github.com/Crocmagnon/reader-hub), Gabriel's
offline-first reading system. It is a fork of [thataboy/plato](https://github.com/thataboy/plato),
itself a fork of [Plato](https://github.com/baskerville/plato), the Rust document reader for Kobo
e-readers.

Gabriel reads mostly Readeck articles, on a Kobo Libra H2O. What bothers him today:

- KOReader's network actions are blocking and synchronous and take over the screen: Wi-Fi prompts,
  "online" plugin actions;
- KOReader's shell (file manager, collections, menus) is complex and busy, and gives him no good way
  to choose what to read next;
- Nickel imposes publisher colours and sizes and pushes the store.

What he wants, and what this client serves:

- a reading device that **never blocks the screen for the network**, unless an action is explicitly
  blocking, and syncs in the background;
- **libraries defined on the server** (articles now, books and feeds later), browsable and filterable
  on the device;
- a **simple, minimal interface** he finds pleasant: after trying Plato, thataboy's fork and KOReader
  side by side on the device, he prefers thataboy's fork (minimal, fast page turns, non-blocking
  Wi-Fi, dark mode, good rendering of articles and books once document CSS is ignored).

The server and its device protocol are designed in reader-hub
(`docs/superpowers/specs/2026-11-28-reader-hub-design.md`, called "the server design" below), and its
first slice (Readeck only) is deployed. This document designs the client's first slice.

## Goals (first slice)

- Show reader-hub's Readeck library in Plato's home view, sorted by the server's rank, with
  documents downloaded in the background and readable offline.
- Send reading progress, "read" and "unread" to reader-hub; apply what the server reconciled.
- Sync in the background, triggered by natural moments, never blocking the screen and never showing
  an error dialog.
- Keep everything thataboy's fork already does (local libraries, reader, settings).

## Non-goals (first slice)

- Filtering by label (Plato's `categories`): planned right after the slice; small.
- Covers served by the server (Plato renders its own thumbnails from the file), client
  self-update, books and feeds (they come with the server's BookOrbit and Miniflux adapters),
  several reader-hub libraries in practice (the design supports them, the server defines one).
- Native locator cache on the server (one Kobo for now; the device's own reading state covers it,
  see "Positions").
- Taking over the old `2 - Readeck` folder or KOReader's state: the two coexist during the
  transition; Gabriel removes the old setup by hand once satisfied.
- The X4 Pro client (a CrossPoint fork, later; it will be named reader-x4).
- The normative definition of the text count behind positions, with its test EPUBs: deferred to the
  reader-x4 slice, when a second engine needs it *(Gabriel's decision, raised in review)*. Until
  then the Kobo marks its positions approximate (see "Positions").
- A safety net for an article finished by mistake (see "Reading state").

## Anti-goals

- A network operation that freezes the interface, shows a modal, or steals focus. A sync failure is
  a status line, not a dialog.
- Losing a reading position or a "read" gesture made offline.
- A reply cut by a Wi-Fi drop looking like a mass removal of documents.
- Replacing or deleting the document open on screen.
- Diverging from thataboy's fork in ways that make pulling its updates painful.

## Constraints

- Language: Rust, inside the fork's existing crates. No second process, no hook.
- Licence: AGPL-3.0 (Plato's). The README credits Plato and thataboy.
- Device: Kobo Libra H2O (model 384, firmware 4.38, armv7 hard-float, glibc 2.19 sysroot), 512 MB
  RAM, 1 GHz CPU, slow and short-lived Wi-Fi. Cross-built with koxtoolchain `kobov4` and the
  `arm-unknown-linux-gnueabihf` Rust target (proved by the spike builds of 2026-11-29).
- Second device since 2026-12-02: Kobo Libra Colour (model 390, firmware 4.46, MediaTek MT8113T),
  same binary, its own reader-hub token. MediaTek constraints: no sleep while plugged in (kernel
  hang), Wi-Fi level read from the driver's dBm. See
  `docs/plans/2026-12-02-libra-colour-feasibility.md`.
- On both devices, Nickel is told to ignore `.adds/` (`ExcludeSyncFolders`), or it indexes
  reader-kobo's icons as books.
- Launched from NickelMenu, like KOReader today (`.adds/nm/perso`).
- The device protocol is reader-hub's and is not changed by this slice
  (`internal/adapters/httpapi/wire.go` in reader-hub is the reference JSON).
- Local iteration: the fork's SDL emulator (`cargo run -p emulator`) and `cargo test` on the
  workstation.

## Approaches considered

### Base of the client *(Gabriel's decision, after on-device trials)*

1. **KOReader plugin** (Lua): fastest, keeps KOReader's crengine rendering, but the interface stays
   KOReader's widget toolkit, the very thing Gabriel finds busy.
2. **Plato with crengine** (Rust shell, KOReader's engine behind a C++ shim, after moyue-kindle): a
   spike built and ran it, but links, table of contents and selection were missing, Bikepunk showed
   black margins, and finishing it means weeks of C++/FFI work. Kept as a fallback if Plato's own
   engine fails on too many books.
3. **Plato** (upstream): good, minimal; slower page turns than thataboy's fork in Gabriel's trial.
4. **thataboy's fork** *(chosen)*: Plato plus themes, CSS tweaks, cover view, progress bars, engine
   fixes; 153 commits ahead of upstream and 0 behind, active (last commit 2026-11-23). Its own EPUB
   engine renders Readeck articles well with a user stylesheet, and books well with
   `ignore-document-css = true`.
5. From scratch in Rust: rewriting Plato's hardware layer (e-ink refresh, touch, Wi-Fi, suspend,
   frontlight) before reading a line. Rejected.

### Where sync lives *(Gabriel's decision)*

1. **In Plato, in Rust** *(chosen)*: a sync module on its own thread, driven by Plato's events,
   with direct access to reading states and the home view.
2. An external Go program through Plato's hooks: reuses reader-hub's Go types and isolates crashes,
   but hooks can neither read nor set a position or a status, run only while a directory is
   selected, and would need a protocol extension plus two programs talking. More plumbing than it
   saves.

## Design

### Naming and repository *(Gabriel's decision for the name; layout is the designer's call)*

- Repository `Crocmagnon/reader-kobo`, a GitHub fork of `thataboy/plato`, default branch `main`,
  remote `upstream` = thataboy. Updates from thataboy are merged in; generic fixes (engine,
  rendering) are offered to thataboy.
- Repository and install directory **reader-kobo** (`.adds/reader-kobo`), README. The NickelMenu
  entry reads **Reader hub** *(Gabriel's decision)*. Internal crate and binary names stay `plato` so that merges from upstream stay cheap.
- reader-hub code lives in new files (a `reader_hub` module in the core crate, plus the minimum
  hooks into existing views), so that upstream merges touch few lines.

### Configuration and storage

- `Settings.toml` gets a `[reader-hub]` section: `url`, `token` (a device token issued by the
  server's `add-device` command; see the header of `hosts/srv-1/services/reader-hub.nix` in
  nixos-config), and `library-path` (default `/mnt/onboard/.reader-hub`). Without this section, the
  fork behaves exactly like thataboy's.
- `/mnt/onboard/.reader-hub/` is hidden from Nickel (dot directory) and declared as a Plato library
  in database mode. It holds:
  - the files, flat, named by document ID and file version (`<document-id>-<version-prefix>.epub`);
  - Plato's own `.metadata.json` and `.reading-states/`, as for any library;
  - the client's sync state, in one JSON file written atomically (write to a temp file, then
    rename): the outbound queue, the last adopted state per document, the last complete manifest
    (for display while offline), the last sync time and outcome.
- The user's other Plato libraries (on-board files, the books copied by hand) stay available through
  Plato's library switch.

### Home view: reader-hub libraries as virtual directories

- In the reader-hub library, the directories bar ("Articles | Livres" in the trials) shows
  **reader-hub's libraries** from the manifest instead of filesystem directories. Selecting one
  filters the shelf to the documents whose `ranks` contain that library; selecting none shows all.
  A document in two libraries is stored once.
- A new sort method, **server rank**, is the default for this library: the document's rank in the
  selected library (with all selected, by first library then rank). Plato's other sort methods stay
  available.
- Metadata shown comes from the manifest (title, authors, site as the second-column author for
  articles), not from re-reading the EPUB.
- The bottom bar's library label ("Test thataboy (120 items)" in the trials) becomes the **status
  line**: "Synchronisé à 19 h 26", "Synchronisation…", "Hors ligne, 3 en attente", or a one-line
  error ("Serveur injoignable", "Jeton refusé"). Times in the device's local time. No dialog, ever.
- Tapping the status line opens the library menu (Plato's existing `LibraryMenu`, opened by a tap
  on the library label); a "Synchroniser" entry there triggers a sync *(Gabriel's decision)*.

### Sync

- **Triggers** *(Gabriel validated)*: opening the reader-hub library (home view shown), closing a
  document of that library, a read/unread gesture, the "Synchroniser" entry. Nothing while reading,
  nothing periodic. At most one sync runs at a time; a trigger during a sync schedules one more
  pass after it.
- **Wi-Fi**: if Wi-Fi is off, the sync module turns it on through Plato's existing asynchronous
  path and waits for `DeviceEvent::NetUp`; if it turned Wi-Fi on itself, it turns it off when done
  (downloads included). If Wi-Fi does not come up within a bounded time, the sync is abandoned and
  the status line says "Hors ligne".
- **One request**: `POST {url}/api/v1/sync` with `Authorization: Bearer {token}`, body
  `{"updates": [...queue...], "held": {document_id: file_version}}`. The HTTP call runs on the sync
  thread, never on the UI thread; results come back to the UI as events.
- **Reply check**: the manifest is used only if it parsed completely, `complete` is true, and the
  number of documents equals `count`. Otherwise the sync is a failure: nothing is deleted, the queue
  is kept.
- **After a complete reply**:
  1. download missing files and files held in an older version (`GET {url}/api/v1/files/{version}`
     with the same bearer), to a temp file then rename; never replace the file of the open document,
     do it once it is closed;
  2. drop from the queue every update that was sent in this request (the server applied or
     absorbed them all; updates queued meanwhile stay);
  3. record the `tokens` mapping (cycle token → cycle number) and rewrite queued updates that cite a
     now-known token to cite the number;
  4. for each document: adopt the server state field by field, **except fields that still have
     queued updates** (see "Reading state"), and except documents Plato cannot apply it to yet:
     the open document (the reader would overwrite its state on close) and documents whose current
     file is not on disk; they keep their adopted state until the sync that follows their close or
     download, which adopts and applies it;
  5. delete documents no longer listed (file, Plato metadata, reading state), **never the open
     document**, which is deleted once closed;
  6. refresh the home view.
- Downloads can be resumed across syncs: a missing file is simply fetched again next time. A
  document whose file is not downloaded yet is not listed; it appears once downloaded.
  *(Changed during the build: the greyed-out, unopenable entry was dropped; listing only what can
  be opened costs nothing.)*

### Reading state

The client keeps, per document, the **adopted** server state: `cycle`, `status`, `position`,
`position_rev`, `position_write_id`, plus `last_write_id`, the ID of its own last position write.
The rules are the server design's ("Reading state and reconciliation"); the client's side is:

- **Updates** carry a random ID (UUID v4), the document ID, and their cycle: the adopted `cycle`
  number, or the `cycle_token` of a not-yet-acknowledged local "unread".
- **mark_read**: sent when Plato marks the document finished: paging past the last page (Plato's
  existing "No next page" path sets `finished`), or "Mark As > Finished" in the long-press menu.
  *(Gabriel's choice: reaching the end marks read, which archives in Readeck.)*
  Whether a finished document stays listed depends on the library's definition in reader-hub; the
  deployed Readeck library lists unread documents only, so there a finished article leaves at the
  next sync and is deleted from the device; undoing a mistaken finish means unarchiving it in Readeck.
  *(Gabriel's decision, raised in review: accepted for now since it costs nothing to build; a local
  "recently read" view can come later if it bites.)*
- **mark_unread**: sent on "Mark As > New" in the long-press menu (and "Mark As > Reading" on a
  finished document). It carries a fresh `new_cycle_token`; later updates of that document cite
  that token until the server's `tokens` map gives its number. Locally the position resets to the
  start.
- **set_position**: queued when a document of the library is closed and when the device suspends
  while a document is open, not on every page turn. It carries `base_rev` = the adopted
  `position_rev` and `prev_write_id` = `last_write_id`. A queued, unsent set_position for the same
  document and cycle is replaced by the newer one, which gets a new ID but keeps the replaced one's
  `base_rev` and `prev_write_id` (the server never saw the replaced one).
- **Adopting the manifest**: a field is adopted only if no update for it is queued. Adopting a newer
  cycle resets the local position and status. Adopting a position updates `position_rev` (the base
  for the next write) **only when the position is actually applied** (see below); a position not
  applied yet does not advance the base.
- **Server restored from backup**: if the manifest's `position_rev` is lower than the adopted one,
  the client queues its local position again as a fresh set_position with `base_rev` = the
  manifest's revision.

### Positions

- **The protocol position** is the server design's format 1: file version, spine index, fraction of
  that spine document's text (0 to 1), approximate flag. In this slice every document is a Readeck
  article with a single spine document, so the fraction is the fraction of the article's text.
- **Plato's native position** is a byte offset into the concatenated spine documents
  (`current_page` in its reading state for reflowable documents). The client converts:
  - native → protocol: spine index from the offset, then the count of text code points before the
    offset in that spine document's DOM, divided by its total text code points;
  - protocol → native: walk the DOM to the node holding that text count, take its byte offset, and
    let Plato resolve the page containing it.
  The text count is the builder's simple approximation of the server design's definition
  (whitespace collapsed, one separator per block, Unicode code points). Since the normative
  definition is deferred to the reader-x4 slice, **every position the Kobo sends is marked
  `approximate: true`**, so that no stored position claims an exactness a later definition could
  silently contradict.
- **Using Plato's own state first**: when the manifest's `position_write_id` equals the client's
  `last_write_id`, the server still holds what this device wrote: Plato reopens from its own reading
  state, exactly where the reader left. The protocol position is converted and applied only when
  someone else moved it (the write IDs differ: Readeck on the web or phone, another device later).
  Such a position is applied as a best effort, whatever its approximate flag.
- **Open document**: a new server position for the document on screen is not applied while it is
  open (and so does not advance the base); it is applied at next opening if still current.

### Testing

- The protocol logic (queue, coalescing, adoption, token rewriting, reply checks, conversion of
  positions) lives in the `reader_hub` module with no UI dependency, and is unit-tested with
  `cargo test` against JSON fixtures in reader-hub's wire format.
- The position conversion is tested on fixture EPUBs, including real Readeck articles: native →
  protocol → native lands on the same page.
- An end-to-end check runs the client logic against a local reader-hub (the server's fake Readeck
  from its e2e tests can seed it), then on the emulator, then on the device.

## Left to the builder

- Module boundaries inside `reader_hub`, the HTTP client crate (a small blocking client on the sync
  thread is enough; TLS must work on the device, with the CA bundle the fork can ship), JSON types.
- How the virtual directories plug into the home view's existing `directories_bar` and `shelf`,
  with the smallest diff to upstream code.
- The bounded Wi-Fi wait (a few tens of seconds) and the exact status-line wording.
- The user stylesheet for Readeck's info box (`css/epub-user.css`, tried on device on 2026-11-29)
  ships with the fork.
