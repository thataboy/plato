# reader-kobo first slice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Plato (thataboy's fork) shows reader-hub's libraries, syncs reading state and files in the background without ever blocking the screen, and installs on the Kobo as "Reader hub".

**Architecture:** A `reader_hub` module in `plato-core` holds the protocol logic as pure, unit-tested code (wire types, client state, queue, reply adoption, position conversion) plus a sync worker thread doing HTTP and downloads. The UI side touches existing code minimally: `Library::list` gains virtual directories (the reader-hub libraries), a no-op `Rank` sort keeps the server order, and the app/emulator event loops route `Event::ReaderHub(..)` between the worker and the home view (status line, menu entry, triggers). Local gestures are not intercepted one by one: at each trigger, the client diffs Plato's reading states against what it last recorded and queues the corresponding updates.

**Tech Stack:** Rust (workspace crates `plato-core`, `plato`, `emulator`), serde/serde_json, reqwest blocking + rustls (already dependencies of `plato-core`), the emulator's control socket (`tools/emu`, PR #1) for UI checks.

**Spec:** `docs/superpowers/specs/2026-11-29-reader-kobo-design.md` (this repo). Server reference: `~/Projects/github.com/Crocmagnon/reader-hub`, spec `docs/superpowers/specs/2026-11-28-reader-hub-design.md` ("Reading state and reconciliation", "Device protocol"), wire format `internal/adapters/httpapi/wire.go`, reconciliation `internal/domain/reading/reconcile.go`.

## Global Constraints

- The device protocol is reader-hub's and is not changed: `POST {url}/api/v1/sync` with `Authorization: Bearer {token}`, body `{"updates": [...], "held": {document_id: file_version}}`; files from `GET {url}/api/v1/files/{version}`; JSON exactly as `wire.go`.
- Without a `[reader-hub]` section in `Settings.toml`, the program behaves exactly like thataboy's fork.
- No network operation runs on the UI thread, shows a modal or steals focus; sync failures surface only in the status line.
- A reply is used only if it parsed completely, `complete` is true and `documents.len() == count`; otherwise nothing is deleted and the queue is kept.
- The document open on screen is never replaced nor deleted; that happens once it is closed.
- Every position the client sends has `"format": 1` and `"approximate": true`.
- Update IDs and cycle tokens are random UUID v4 strings.
- Client state is written atomically (temp file + rename) to `<library-path>/.reader-hub-state.json`.
- Files are stored flat in `library-path` as `<document_id>-<first 12 hex chars of version>.epub`.
- New user-visible strings are French ("Synchronisé à 19 h 26", "Synchronisation…", "Hors ligne, 3 en attente", "Serveur injoignable", "Jeton refusé", "Synchroniser"); Plato's existing strings stay as they are.
- Crate and binary names stay `plato`; keep diffs to upstream files small (new code in new files under `crates/core/src/reader_hub/`).
- Each task: its own branch stacked on the previous one, a **draft PR** against the previous task's branch (Task 1 against `emulator-control`, PR #1), review fixes as separate commits.
- Do not pass `-count`-style cache busting; run `cargo test -p plato-core` (after `./tools/dev-env.sh` once) and `cargo build -p emulator -p plato` before each commit.

## Review Focus

1. A reply cut by a Wi-Fi drop (truncated JSON, or `complete` missing/false, or count mismatch) → no deletion, queue kept, status "Serveur injoignable" (Task 2 test `truncated_reply_changes_nothing`, Task 5 test `worker_keeps_queue_on_truncated_body`).
2. Gestures made while a sync is in flight → kept for the next sync, not dropped with the sent batch (Task 2 test `updates_queued_during_flight_survive_ack`).
3. A server position arriving for the document currently open → not applied, base not advanced, applied at next opening if still current (Task 2 test `position_for_open_document_is_deferred`).
4. Wi-Fi never coming up (no network, airplane) → sync abandoned after the bounded wait, status "Hors ligne, N en attente", Wi-Fi turned back off if the client turned it on (Task 5 test `worker_gives_up_without_network`).
5. Device restarted mid-download or mid-state-write → partial file or temp state never taken for a real one; next sync fetches again (Task 5 test `interrupted_download_is_refetched`, Task 1 test `state_save_is_atomic`).

---

### Task 1: Wire types, settings and client state

**Files:**
- Create: `crates/core/src/reader_hub/mod.rs`, `crates/core/src/reader_hub/wire.rs`, `crates/core/src/reader_hub/state.rs`, `crates/core/tests/fixtures/reader_hub/manifest.json`
- Modify: `crates/core/src/lib.rs` (declare `pub mod reader_hub;`), `crates/core/src/settings/mod.rs` (add the settings struct and field), `crates/core/Cargo.toml` (add `uuid = { version = "1", features = ["v4", "serde"] }`)

**Interfaces:**
- Produces (in `reader_hub::wire`, all `Serialize + Deserialize + Debug + Clone + PartialEq`, field names exactly as `wire.go`):
  - `SyncRequest { updates: Vec<Update>, held: BTreeMap<String, String> }`
  - `Update { id: String, document_id: String, cycle: Option<i64> /* skip if None */, cycle_token: Option<String> /* skip if None */, kind: Kind, position: Option<Position> /* skip if None */, new_cycle_token: Option<String> /* skip if None */, base_rev: i64, prev_write_id: String }`, `enum Kind { SetPosition, MarkRead, MarkUnread }` serialized `set_position|mark_read|mark_unread`
  - `Position { format: u32, file: String, spine: usize, fraction: f64, approximate: bool }`
  - `Manifest { libraries: Vec<LibraryDef>, documents: Vec<Document>, tokens: BTreeMap<String, i64>, count: usize, complete: bool }`, `LibraryDef { id, name, sources, labels, status, sort }`, `Document { id, source, title, site, lang, description, authors, labels, added_at: String, file, file_size: u64, state: State, ranks: BTreeMap<String, usize> }`, `State { cycle: i64, status: String /* unread|reading|read */, position: Position, position_rev: i64, position_write_id: String }`
  - `pub fn parse_reply(body: &[u8]) -> Result<Manifest, ReplyError>`; `ReplyError::{Malformed, Incomplete}`: `Incomplete` when `!complete || documents.len() != count`.
- Produces (in `reader_hub::state`):
  - `ClientState { queue: Vec<Update>, docs: BTreeMap<String, DocState>, tokens: BTreeMap<String, i64>, manifest: Option<Manifest>, last_sync: Option<SyncOutcome> }` (serde, `Default`)
  - `DocState { adopted: Option<State>, last_write_id: String, local: LocalSnapshot, pending_cycle_token: Option<String> }`
  - `LocalSnapshot { status: LocalStatus, position: Option<Position> }`, `enum LocalStatus { New, Reading, Finished }` (what the client last recorded from Plato for this document)
  - `SyncOutcome { at: String /* RFC 3339 local */, result: SyncResult }`, `enum SyncResult { Ok, Offline, Unreachable, Unauthorized }`
  - `impl ClientState { pub fn load(path: &Path) -> ClientState /* default if missing or unreadable */; pub fn save(&self, path: &Path) -> io::Result<()> /* temp + rename */ }`
  - `pub const STATE_FILE: &str = ".reader-hub-state.json";`
- Produces (in `settings`): `ReaderHubSettings { url: String, token: String, library_path: PathBuf /* default /mnt/onboard/.reader-hub */ }` and `Settings.reader_hub: Option<ReaderHubSettings>` serialized under `[reader-hub]` (kebab-case, omitted when `None`).

- [ ] **Step 1: Write the failing tests** in `wire.rs` / `state.rs` `#[cfg(test)]` modules:
  - `manifest_fixture_round_trips`: `parse_reply` on `tests/fixtures/reader_hub/manifest.json` (one library `{"id":"readeck-unread","status":"not_read",...}`, two documents, one with `"ranks":{"readeck-unread":0}`, `tokens {"tok-1": 3}`, `count: 2`, `complete: true` as the last key) returns `Ok` with 2 documents and `tokens["tok-1"] == 3`.
  - `incomplete_reply_is_rejected`: same JSON with `complete:false` → `Err(Incomplete)`; with `count: 3` → `Err(Incomplete)`; truncated at half length → `Err(Malformed)`.
  - `update_serializes_like_wire_go`: a `MarkUnread` with `cycle: None`, `cycle_token: Some("t")`, `new_cycle_token: Some("n")` serializes without `cycle` and `position` keys and with `"kind":"mark_unread"`.
  - `settings_without_section_are_unchanged`: parsing a `Settings.toml` without `[reader-hub]` gives `reader_hub == None` and re-serializing emits no `reader-hub` key; with `[reader-hub] url = "https://h" token = "t"` gives `library_path == "/mnt/onboard/.reader-hub"`.
  - `state_save_is_atomic`: `save` to a temp dir leaves no `*.tmp` file and `load` returns an equal state; `load` on a file containing `{"queue": [` returns `ClientState::default()`.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub` → FAIL (module missing).
- [ ] **Step 3: Implement** the types and functions above.
- [ ] **Step 4: Run** `cargo test -p plato-core reader_hub` → PASS; `cargo build -p emulator -p plato` → OK.
- [ ] **Step 5: Commit** `feat(reader-hub): wire types, settings section and client state`, push branch `rh-1-wire`, open draft PR against `emulator-control`.

### Task 2: Queue and reply adoption (pure logic)

**Files:**
- Create: `crates/core/src/reader_hub/sync.rs`

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `pub struct LocalDoc { pub id: String, pub status: LocalStatus, pub position: Option<Position>, pub open: bool }`: Plato's current view of a reader-hub document, built by Task 6.
  - `pub fn record_local(state: &mut ClientState, docs: &[LocalDoc])`: diffs each doc against `state.docs[id].local` and queues updates:
    - `New/Reading → Finished`: `mark_read`;
    - `Finished → New|Reading`, or `Reading → New`: `mark_unread` with a fresh `new_cycle_token` (stored in `pending_cycle_token`; following updates of that doc cite it as `cycle_token` instead of `cycle`); local position reset to `None`;
    - position changed (and status not `New`): `set_position` with `base_rev = adopted.position_rev` (0 if none), `prev_write_id = last_write_id`; an unsent `set_position` for the same doc and cycle reference already in the queue is replaced (new ID, same `base_rev` and `prev_write_id`); `last_write_id` = the new update's ID;
    - then `local` is updated to the new snapshot.
  - `pub fn take_batch(state: &ClientState) -> SyncRequest`: the whole queue plus `held` from `docs` that have a downloaded file (Task 5 passes the file map; signature `take_batch(state: &ClientState, held: &BTreeMap<String, String>) -> SyncRequest`).
  - `pub struct Plan { pub download: Vec<(String /*doc id*/, String /*version*/)>, pub delete: Vec<String>, pub apply_status: Vec<(String, LocalStatus)>, pub apply_position: Vec<(String, Position)>, pub deferred: Vec<String> }`
  - `pub fn adopt(state: &mut ClientState, sent: &[String] /*update IDs sent*/, reply: Manifest, held: &BTreeMap<String, String>, open: Option<&str>) -> Plan`:
    1. remove from `queue` the updates whose ID is in `sent`;
    2. merge `reply.tokens` into `state.tokens`; rewrite queued updates whose `cycle_token` is known to `cycle: Some(n), cycle_token: None`; clear `pending_cycle_token` once known;
    3. for each document: adopt `cycle` and `status` unless a status update for it is still queued; a newer cycle resets `local` to `New`/`None` and yields `apply_status(New)`; a status change yields `apply_status`;
    4. position: if `position_write_id == last_write_id` (or no position update queued and position unchanged) adopt silently (`adopted.position_rev` updated); else if a `set_position` for it is queued, skip; else if the doc is `open`, push to `deferred` and do not touch `adopted`; else push to `apply_position` and adopt;
    5. if `reply.position_rev < adopted.position_rev` (server restored), queue the local position again as a `set_position` with `base_rev = reply.position_rev`;
    6. `download` = documents whose `file` differs from `held` (skip the open doc); `delete` = held documents not listed (skip the open doc); `state.manifest = Some(reply)`.

- [ ] **Step 1: Write the failing tests** in `sync.rs`:
  - `finishing_queues_mark_read`, `marking_new_queues_unread_with_token` (token cited by a following `set_position`), `position_change_queues_set_position_with_base_and_prev`, `unsent_positions_coalesce` (two changes → one queued update, second's position, first's `base_rev`/`prev_write_id`, new ID).
  - `ack_drops_only_sent_updates` and `updates_queued_during_flight_survive_ack`: queue A, take batch, queue B, `adopt(sent=[A])` → queue == [B].
  - `tokens_rewrite_pending_updates`: reply `tokens {"tok": 4}` → queued update with `cycle_token "tok"` becomes `cycle: Some(4)`.
  - `queued_field_is_not_adopted`: status update queued → manifest status not adopted, no `apply_status`.
  - `own_write_is_adopted_silently`: `position_write_id == last_write_id` → no `apply_position`, `adopted.position_rev` updated.
  - `foreign_position_is_applied`: different write ID, nothing queued → `apply_position` contains it.
  - `position_for_open_document_is_deferred`: same but `open == Some(id)` → in `deferred`, `adopted.position_rev` unchanged; a second `adopt` with `open == None` applies it.
  - `newer_cycle_resets_local`.
  - `server_restore_resends_position`.
  - `downloads_and_deletes_skip_open_document`.
  - `truncated_reply_changes_nothing`: this lives in Task 5's worker, which never calls `adopt` on a `ReplyError`; here assert `adopt` is the only function mutating `queue` on reply by checking a `ClientState` is unchanged when only `parse_reply` fails (call sequence helper `apply_reply(state, sent, body, held, open) -> Result<Plan, ReplyError>` that parses then adopts).
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub::sync` → FAIL.
- [ ] **Step 3: Implement** `record_local`, `take_batch`, `adopt`, `apply_reply`.
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): outbound queue and reply adoption`, branch `rh-2-sync`, draft PR against `rh-1-wire`.

### Task 3: Position conversion for EPUB

**Files:**
- Create: `crates/core/src/reader_hub/position.rs`, fixture EPUBs under `crates/core/tests/fixtures/reader_hub/` (two real Readeck article EPUBs; get them from the Kobo's `2 - Readeck` folder copy in `/tmp/claude-1000/-home-gaugendre-Projects-github-com/e037cf49-912f-4860-81f6-cbb8ef163c13/scratchpad/` if present, otherwise ask the controller)

**Interfaces:**
- Consumes: `crate::document::epub::EpubDocument` (its spine `Chunk`s and DOM; a native position for a reflowable EPUB is the byte offset `ReaderInfo::current_page` = offset of the spine chunk + offset inside the chunk's XHTML source).
- Produces:
  - `pub fn to_protocol(doc: &mut EpubDocument, version: &str, offset: usize) -> Option<Position>`: spine index from the offset; fraction = text code points before the offset in that spine document / total text code points; `format: 1`, `approximate: true`.
  - `pub fn to_native(doc: &mut EpubDocument, pos: &Position) -> Option<usize>`: the byte offset of the text node holding that count (clamped to the spine document).
  - Text count rule: text nodes only, whitespace runs collapsed to one space, one separator counted at each block element boundary, Unicode code points; `<head>`, `<script>`, `<style>` skipped.

- [ ] **Step 1: Write the failing tests**: `start_is_zero` (offset of the first text → fraction 0.0), `end_is_one` (last text → ≥ 0.99), `fraction_is_monotonic` (sampled offsets increasing → fractions non-decreasing), `round_trip_lands_on_same_page` (for 10 page starts of a Readeck fixture opened at the default layout, `to_native(to_protocol(o))` resolves to the same page index via `EpubDocument::resolve_location`), `out_of_range_spine_is_none`.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub::position` → FAIL.
- [ ] **Step 3: Implement** using the engine's existing parsing of the chunk (reuse `EpubDocument`'s DOM walk; no new XML parser).
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): convert Plato offsets to protocol positions`, branch `rh-3-position`, draft PR against `rh-2-sync`.

### Task 4: Virtual directories and rank order in the library

**Files:**
- Modify: `crates/core/src/library.rs` (`Library::list`, new field and setter), `crates/core/src/metadata.rs` (`SortMethod::Rank`, label), the sort menu builder in `crates/core/src/view/home/mod.rs` (one entry)

**Interfaces:**
- Produces:
  - `pub struct VirtualDirs { pub order: Vec<(String /*library name*/, Vec<PathBuf> /*relative paths in rank order*/)> }`
  - `impl Library { pub fn set_virtual_dirs(&mut self, dirs: Option<VirtualDirs>) }`
  - With virtual dirs set, `list(prefix, query, skip_files)`: at `home`, dirs = `home/<name>` for each library (in order), files = every listed path once, ordered by (first library index, rank); at `home/<name>`, files = that library's paths in rank order, no subdirectories. Query filtering applies as today. Without virtual dirs, behaviour unchanged.
  - `SortMethod::Rank` (label "Rank"): stable no-op comparator, so the order returned by `list` is kept; `reverse_order()` false.

- [ ] **Step 1: Write the failing tests** in `library.rs` tests: `virtual_dirs_list_libraries_as_directories`, `virtual_dir_lists_its_documents_in_rank_order`, `document_in_two_libraries_is_listed_once_at_home`, `without_virtual_dirs_listing_is_unchanged` (build a `Library` in Filesystem or Database mode over a temp dir with three small files).
- [ ] **Step 2: Run** `cargo test -p plato-core library` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS; `cargo build -p emulator`.
- [ ] **Step 5: Commit** `feat(library): virtual directories and rank sort`, branch `rh-4-library`, draft PR against `rh-3-position`.

### Task 5: Sync worker (HTTP, downloads, Wi-Fi wait)

**Files:**
- Create: `crates/core/src/reader_hub/worker.rs`

**Interfaces:**
- Consumes: Tasks 1–2 (`ClientState`, `take_batch`, `apply_reply`, `Plan`).
- Produces:
  - `pub enum Command { Sync, NetUp, Snapshot(Vec<LocalDoc>), SetOpen(Option<String>) }`
  - `pub enum Notice { Status(StatusLine), WantWifi(bool), Applied(Plan, Manifest) }`, `pub enum StatusLine { Syncing, SyncedAt(String /*"19 h 26"*/), Offline(usize), Unreachable, Unauthorized }` with `impl Display` giving the French strings of the Global Constraints.
  - `pub fn spawn(settings: ReaderHubSettings, online: bool, notices: impl Fn(Notice) + Send + 'static) -> Sender<Command>`: one thread; `Snapshot` runs `record_local` and saves state; `Sync` (coalesced: a `Sync` received while syncing schedules exactly one more pass): if not online, emit `WantWifi(true)` and wait for `NetUp` up to `WIFI_WAIT = 45 s`, else `Status(Offline(queue.len()))`; POST the batch (timeout 30 s); 401/403 → `Unauthorized`; other failure or `ReplyError` → `Unreachable`, state untouched; success → `apply_reply`, save state, download each `plan.download` to `<file>.part` then rename to the flat name (Global Constraints), skip failures (refetched next time), emit `Applied(plan, manifest)` then `Status(SyncedAt(..))`; emit `WantWifi(false)` at the end if it asked for Wi-Fi.
- [ ] **Step 1: Write the failing tests** with a `std::net::TcpListener` fake server in the test module (no new dev-dependency): `worker_posts_queue_and_applies_reply` (fake returns the Task 1 fixture; queue emptied, `Applied` received, files written), `worker_keeps_queue_on_truncated_body`, `worker_reports_unauthorized_on_401`, `worker_gives_up_without_network` (online false, no `NetUp` within a test-shortened wait → `Offline(n)`, `WantWifi(true)` then `WantWifi(false)`; make the wait a parameter of an internal `spawn_with(settings, online, wifi_wait, notices)`), `interrupted_download_is_refetched` (fake closes mid-body → no final file, `.part` removed or ignored, next sync downloads it), `syncs_coalesce`.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub::worker` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): background sync worker`, branch `rh-5-worker`, draft PR against `rh-4-library`.

### Task 6: Wiring into Plato (app, emulator, home view)

**Files:**
- Create: `crates/core/src/reader_hub/glue.rs` (conversions between Plato's `Info`/`ReaderInfo` and `LocalDoc`/`Plan`, kept out of upstream files), `tools/fake-hub.py`
- Modify: `crates/core/src/view/mod.rs` (`Event::ReaderHub(reader_hub::worker::Notice)`, `EntryId::ReaderHubSync`), `crates/plato/src/app.rs` and `crates/emulator/src/main.rs` (spawn the worker when `settings.reader_hub` is set; triggers; Wi-Fi requests; routing to Home like the existing `Fetcher*` events), `crates/core/src/view/home/mod.rs` (library menu entry, applying `Plan`, status line), `crates/core/src/view/home/library_label.rs` or `bottom_bar.rs` (status text)

**Interfaces:**
- Consumes: everything above; `Library::{add_document, remove, set_status, sync_reader_info, set_virtual_dirs}`.
- Behaviour to implement:
  - Startup: if `[reader-hub]` is set, ensure a Plato library entry exists for `library_path` (append to `settings.libraries` in memory, name "Reader hub", mode database, sort `Rank`), create the directory, `spawn` the worker with `context.online`.
  - Triggers (each sends `Snapshot(local docs)` then `Sync`): Home shown with the reader-hub library selected (startup, library switch, back from reader), a Reader of a reader-hub document closed (after `Reader::quit` synced its info), `SetStatus` on a reader-hub document, the "Synchroniser" entry. `PrepareSuspend` with a reader-hub document open sends `Snapshot` only.
  - `SetOpen(Some(id))` when a Reader opens a reader-hub document, `SetOpen(None)` on close.
  - `WantWifi(b)` → `Event::SetWifi(b)` (app); the emulator treats itself as online. `DeviceEvent::NetUp` → `Command::NetUp`.
  - `Applied(plan, manifest)` → in Home: for each download, `add_document` with an `Info` built from the manifest (title, author = authors joined or site, `added` from `added_at`, `file.path` = flat name, kind "epub"); `remove` for deletions; `set_status` for `apply_status`; for `apply_position`, convert with `position::to_native` and store it as the reading state's `current_page`; `set_virtual_dirs` from the manifest's libraries and ranks; refresh the shelf.
  - Status line: when the reader-hub library is selected, the bottom bar's library label shows the latest `StatusLine` instead of "name (N items)"; tapping it still opens `LibraryMenu`, which gains "Synchroniser" first.
  - `tools/fake-hub.py ROOT [PORT]`: a stdlib HTTP server answering `POST /api/v1/sync` with `ROOT/manifest.json` (logging the request body to stdout) and `GET /api/v1/files/<version>` with `ROOT/files/<version>.epub`; enough for emulator checks.
- [ ] **Step 1: Write the failing tests** for `glue.rs`: `info_from_manifest_document`, `local_doc_from_reader_info` (None → New, finished → Finished, else Reading with `to_protocol` position).
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub::glue` → FAIL.
- [ ] **Step 3: Implement** the glue and the wiring.
- [ ] **Step 4: Verify in the emulator** with `tools/fake-hub.py` serving two Readeck fixture EPUBs and `Settings.toml` pointing `[reader-hub]` at it (`url = "http://127.0.0.1:PORT"`): start with `tools/emu-start.sh`, take screenshots with `tools/emu shot` and look at them: (a) the shelf shows the two documents under a "Readeck" directory with the status line "Synchronisé à …"; (b) open one, page forward three times, go back → the fake hub logs a `set_position`; (c) long-press → Mark As → Finished → logs `mark_read`; (d) edit `manifest.json` to drop a document, tap the status line → "Synchroniser" → it disappears; (e) stop the fake hub, sync → "Serveur injoignable", nothing deleted. Attach the screenshots' descriptions to the PR.
- [ ] **Step 5: Commit** `feat(reader-hub): wire sync into Plato`, branch `rh-6-wiring`, draft PR against `rh-5-worker`.

### Task 7: Packaging for the Kobo

**Files:**
- Modify: `dist.sh` (ship `css/epub-user.css`), `README.md` (reader-kobo intro, credits to Plato and thataboy, install and `[reader-hub]` settings, `Settings.toml` example with `ignore-document-css = true`), `doc/BUILD.md` (host dev: `tools/dev-env.sh`, `tools/emu-start.sh`, `tools/emu`)
- Create: `css/epub-user.css` (the Readeck info-box stylesheet, from `/tmp/claude-1000/-home-gaugendre-Projects-github-com/e037cf49-912f-4860-81f6-cbb8ef163c13/scratchpad/epub-user.css`), `contrib/nickelmenu-reader-hub` (`menu_item : main : Reader hub : cmd_spawn : quiet : exec /mnt/onboard/.adds/reader-kobo/plato.sh`)

- [ ] **Step 1:** Add the files above; check `git check-ignore css/epub-user.css` is empty (force-add if the user stylesheet is ignored).
- [ ] **Step 2:** Cross-build with the koxtoolchain set up in the scratchpad (`/tmp/claude-1000/-home-gaugendre-Projects-github-com/e037cf49-912f-4860-81f6-cbb8ef163c13/scratchpad/tc4`, see `scratchpad/thataboy-build.log` for the exact environment) using `./build.sh` then `./dist.sh`; run the off-device checks (ARM EABI5 hard-float, max GLIBC ≤ 2.18, NEEDED libs present, `.note.ABI-tag` stripped).
- [ ] **Step 3:** Commit `chore: package reader-kobo for the Kobo`, branch `rh-7-dist`, draft PR against `rh-6-wiring`. The controller installs the dist on the device and asks Gabriel for the device token and an on-device test.
