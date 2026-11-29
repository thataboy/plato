# reader-kobo first slice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Plato (thataboy's fork) shows reader-hub's libraries, syncs reading state and files in the background without ever blocking the screen, and installs on the Kobo as "Reader hub".

**Architecture:** A `reader_hub` module in `plato-core`, split like reader-hub's Go service (Task 3b): `domain/` holds the pure rules (types, queue, reply adoption) and declares ports (`Hub`, `StateStore`); `adapters/` implements them (server JSON + HTTP client, state file, EPUB position conversion, Plato library glue); `worker.rs` is the application service running the sync on its own thread. The UI side touches existing code minimally: `Library::list` gains virtual directories (the reader-hub libraries), a no-op `Rank` sort keeps the server order, and the app/emulator event loops route `Event::ReaderHub(..)` between the worker and the home view (status line, menu entry, triggers). Local gestures are not intercepted one by one: at each trigger, the client diffs Plato's reading states against what it last recorded and queues the corresponding updates.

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

### Task 3b: Split reader_hub into domain and adapters *(Gabriel's request)*

Pure restructuring: no behaviour change, every existing test keeps passing (moved with its code). Same concepts as reader-hub's Go layout (domain declares ports, adapters implement them, adapters don't import each other), expressed idiomatically in Rust. Upstream Plato files are not restructured.

**Files:**
- Create: `crates/core/src/reader_hub/domain/{mod.rs,types.rs,queue.rs,adopt.rs,ports.rs}`, `crates/core/src/reader_hub/adapters/{mod.rs,wire.rs,store.rs,epub.rs}`
- Delete (content moved): `crates/core/src/reader_hub/{wire.rs,state.rs,sync.rs,position.rs}`
- Modify: `crates/core/src/reader_hub/mod.rs`, `crates/core/src/settings/mod.rs` only if an import path changes

**Interfaces:**
- `domain::types`: the domain's own types — `Position`, `Update` + `Kind`, `CycleRef`-like fields as today, `ServerState` (today `wire::State`), `ServerDoc` (today `wire::Document`), `LibraryDef`, `Reply` (today `wire::Manifest`, minus the `complete`/`count` envelope, which is a wire concern), `ClientState`, `DocState`, `LocalSnapshot`, `LocalStatus`, `SyncOutcome`, `SyncResult`, `LocalDoc`, `Plan`, `Batch` (today `SyncRequest`). `serde` derives are allowed on types persisted in the client state file (our own format), not to mirror the server's JSON.
- `domain::queue`: `record_local`, `take_batch(state, held) -> Batch`.
- `domain::adopt`: `adopt(state, sent, reply: Reply, held, open) -> Plan`. `apply_reply` moves to the adapter side (it parses then adopts): it becomes `adapters::wire::apply_reply` or is replaced by the worker calling `wire::parse_reply` then `domain::adopt`; keep the `truncated_reply_changes_nothing` guarantee and its test wherever the parse+adopt sequence lives.
- `domain::ports`:
  - `pub trait Hub { fn sync(&self, batch: &Batch) -> Result<Reply, HubError>; fn fetch(&self, version: &str, dest: &Path) -> Result<(), HubError>; }` with `pub enum HubError { Unreachable, Unauthorized, Incomplete }`
  - `pub trait StateStore { fn load(&self) -> ClientState; fn save(&self, state: &ClientState) -> io::Result<()>; }`
- `adapters::wire`: the server-JSON structs (today's `wire.rs` types, kept as the exact mirror of reader-hub's `wire.go`), `parse_reply(body) -> Result<Reply, ReplyError>` (still rejecting `!complete` and count mismatch), conversions domain ↔ wire. The HTTP client implementing `Hub` arrives in Task 5 in this file.
- `adapters::store`: `JsonFileStore { path }` implementing `StateStore` with today's atomic synced write and warning on unreadable file; `STATE_FILE`.
- `adapters::epub`: today's `position.rs` (`to_protocol`, `to_native`) unchanged, now returning `domain::types::Position`.
- `domain` never imports `adapters`, Plato's `document`/`view`/`library`, `reqwest` or `serde_json`; adapters don't import each other.

- [ ] **Step 1:** Move the code and tests into the new layout; introduce the domain types and the wire↔domain conversions; add `ports.rs`.
- [ ] **Step 2:** Add one test `wire_round_trips_through_domain`: fixture manifest → `parse_reply` → `Reply` keeps documents, ranks, tokens and states; a domain `Batch` with one update of each kind serializes exactly as before (compare to the JSON the old `update_serializes_like_wire_go` test asserted).
- [ ] **Step 3:** Run `cargo test -p plato-core reader_hub` (same test count + the new one, all passing), full `cargo test -p plato-core`, `cargo build -p emulator -p plato`; `grep -rn "adapters\|serde_json\|reqwest\|crate::document\|crate::library" crates/core/src/reader_hub/domain` returns nothing.
- [ ] **Step 4:** Commit `refactor(reader-hub): split into domain and adapters`, branch `rh-3b-layout`, draft PR against `rh-3-position`.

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
- Modify: `crates/core/src/reader_hub/adapters/wire.rs` (HTTP client `HttpHub` implementing `domain::ports::Hub`)

**Interfaces:**
- Consumes: Task 3b layout (`domain::{queue, adopt, ports::{Hub, StateStore}}`, `adapters::{wire, store}`); the worker depends on the ports only, `spawn` builds the real adapters.
- Ruling carried from Task 2: the worker never runs `record_local` between `take_batch` and the adoption of that batch's reply; `Snapshot` commands received during a sync are buffered and applied after it.
- Produces:
  - `pub enum Command { Sync, NetUp, Snapshot(Vec<LocalDoc>), SetOpen(Option<String>) }`
  - `pub enum Notice { Status(StatusLine), WantWifi(bool), Applied(Plan, Manifest) }`, `pub enum StatusLine { Syncing, SyncedAt(String /*"19 h 26"*/), Offline(usize), Unreachable, Unauthorized }` with `impl Display` giving the French strings of the Global Constraints.
  - `pub fn spawn(settings: ReaderHubSettings, online: bool, notices: impl Fn(Notice) + Send + 'static) -> Sender<Command>`: one thread; `Snapshot` runs `record_local` and saves state; `Sync` (coalesced: a `Sync` received while syncing schedules exactly one more pass): if not online, emit `WantWifi(true)` and wait for `NetUp` up to `WIFI_WAIT = 45 s`, else `Status(Offline(queue.len()))`; POST the batch (timeout 30 s); 401/403 → `Unauthorized`; other failure or `ReplyError` → `Unreachable`, state untouched; success → `apply_reply`, save state, download each `plan.download` to `<file>.part` then rename to the flat name (Global Constraints), skip failures (refetched next time), emit `Applied(plan, manifest)` then `Status(SyncedAt(..))`; emit `WantWifi(false)` at the end if it asked for Wi-Fi.
- [ ] **Step 1: Write the failing tests.** Worker tests use an in-memory fake `Hub` and `StateStore` (no network); `HttpHub` gets its own tests against a `std::net::TcpListener` fake server (no new dev-dependency): 401 → `Unauthorized`, truncated body → `Incomplete`/`Unreachable`, `fetch` cut mid-body → error and no final file. Worker tests: `worker_posts_queue_and_applies_reply` (fake returns the Task 1 fixture; queue emptied, `Applied` received, files written), `worker_keeps_queue_on_truncated_body`, `worker_reports_unauthorized_on_401`, `worker_gives_up_without_network` (online false, no `NetUp` within a test-shortened wait → `Offline(n)`, `WantWifi(true)` then `WantWifi(false)`; make the wait a parameter of an internal `spawn_with(settings, online, wifi_wait, notices)`), `interrupted_download_is_refetched` (fake closes mid-body → no final file, `.part` removed or ignored, next sync downloads it), `syncs_coalesce`, `snapshot_during_sync_is_applied_after`.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub::worker` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): background sync worker`, branch `rh-5-worker`, draft PR against `rh-4-library`.

### Task 5b: Local stack in reader-hub — real Readeck and reader-hub — and the client's integration tests *(Gabriel's request; run by hand, not in CI)*

The stack (sources + hub) is reader-hub's development environment and lives in the reader-hub repository, so that BookOrbit and Miniflux join it with their adapters later and the X4 client reuses it. Each client keeps its own driver and scenarios and only needs to start the stack and read its `env` file. A dedicated cross-device e2e repository can come later if scenarios span several clients.

**Files (reader-hub repo, `~/Projects/github.com/Crocmagnon/reader-hub`, its own worktree via `git wt-add`, branch `dev-stack`, draft PR against its `main`):**
- Create: `dev/stack/up.sh`, `dev/stack/down.sh`, `dev/stack/readeck.toml.tmpl`, `dev/stack/articles/` (three small static HTML articles written for the test: title, author meta, a few paragraphs, one image), `dev/stack/stack.py` (helpers: Readeck API calls — add bookmark, archive, set progress, get bookmark —, waiting, reading `env`; usable as a library and as a CLI `dev/stack/stack.py readeck archive <id>`…), `dev/stack/README.md`
- Modify: `.gitignore` (`/dev/stack/.cache/`, `/dev/stack/run/`), `README.md` (one line pointing at `dev/stack/README.md`), `CLAUDE.md` (the same pointer)

**Files (this repo):**
- Create: `crates/core/tests/reader_hub_integration.rs`

**Interfaces:**
- `dev/stack/up.sh` (in reader-hub):
  - Readeck: a pinned release binary (latest stable from codeberg.org/readeck/readeck releases, version in a variable at the top), downloaded once into `dev/stack/.cache/` and checksum-verified; started with a config from the template (data dir under `dev/stack/run/`, a free local port, `[extractor] denied_ips = []` so it can fetch local pages); `readeck user` creates a user; an API token is obtained through Readeck's API; the articles are served by `python3 -m http.server` on another local port and added as bookmarks through Readeck's API; wait until they are loaded.
  - reader-hub: built with `go build ./cmd/reader-hub` from the repository's current working tree; config under `dev/stack/run/` (one user, Readeck source with the token, one library `Readeck` status `not_read`, the shortest poll interval the config accepts); `serve` on a free port; wait for the first import; `device-add --user … --name dev --client kobo` → token.
  - Writes `dev/stack/run/env` (shell-sourceable `KEY=value` lines: `READER_HUB_URL`, `READER_HUB_TOKEN`, `READECK_URL`, `READECK_TOKEN`, `ARTICLES_URL`, PIDs) and prints the `[reader-hub]` section for a client's `Settings.toml`. Refuses to start twice; `down.sh` stops everything and removes `run/`.
  - Sources are added to the stack one block per source, so BookOrbit and Miniflux slot in later.
- `reader_hub_integration.rs` (this repo): every test `#[ignore]`; reads the env file at `$READER_HUB_DIR/dev/stack/run/env` (`READER_HUB_DIR` defaults to `~/Projects/github.com/Crocmagnon/reader-hub`), skipping with a message when absent; drives Readeck through its API directly (small helper in the test, or by shelling out to `stack.py`); uses the real `HttpHub`, `JsonFileStore` and domain functions, with bounded waits where reader-hub's poll cycle must run:
  - `first_sync_downloads_the_library`: 3 documents, 3 files fetched, sizes match `file_size`.
  - `finishing_archives_in_readeck`: record a doc `Finished`, sync → within the bound Readeck shows the bookmark archived, and a later sync no longer lists it.
  - `readeck_progress_reaches_the_device`: set `read_progress = 60` in Readeck → a later sync yields an `apply_position` with fraction ≈ 0.6, `approximate: true`.
  - `archived_in_readeck_is_deleted`: archive a bookmark in Readeck → a later sync yields `delete` containing it.
  - `position_reaches_readeck`: record `Reading` at fraction 0.5 → Readeck's `read_progress` becomes 50 within the bound.

- [ ] **Step 1 (reader-hub):** Write the stack; `dev/stack/up.sh` then `down.sh` run cleanly twice in a row; `mise run lint` and `mise run test` still pass; commit, push, draft PR (French title and body).
- [ ] **Step 2 (this repo):** Write the ignored tests.
- [ ] **Step 3:** `$READER_HUB_DIR/dev/stack/up.sh && cargo test -p plato-core --test reader_hub_integration -- --ignored --test-threads=1; $READER_HUB_DIR/dev/stack/down.sh` → 5 passed (with `READER_HUB_DIR` pointing at the `dev-stack` worktree); plain `cargo test -p plato-core` → ignored tests skipped, the rest passes.
- [ ] **Step 4:** Commit `test(reader-hub): integration tests against the local stack`, branch `rh-5b-stack`, draft PR against `rh-5-worker`, linking the reader-hub PR.

### Task 6: Wiring into Plato (app, emulator, home view)

**Files:**
- Create: `crates/core/src/reader_hub/adapters/plato.rs` (conversions between Plato's `Info`/`ReaderInfo` and the domain's `LocalDoc`/`Plan`, kept out of upstream files)
- Modify: `crates/core/src/view/mod.rs` (`Event::ReaderHub(reader_hub::worker::Notice)`, `EntryId::ReaderHubSync`), `crates/plato/src/app.rs` and `crates/emulator/src/main.rs` (spawn the worker when `settings.reader_hub` is set; triggers; Wi-Fi requests; routing to Home like the existing `Fetcher*` events), `crates/core/src/view/home/mod.rs` (library menu entry, applying `Plan`, status line), `crates/core/src/view/home/library_label.rs` or `bottom_bar.rs` (status text)

**Interfaces:**
- Consumes: everything above; `Library::{add_document, remove, set_status, sync_reader_info, set_virtual_dirs}`.
- Behaviour to implement:
  - Startup: if `[reader-hub]` is set, ensure a Plato library entry exists for `library_path` (append to `settings.libraries` in memory, name "Reader hub", mode database, sort `Rank`), create the directory, `spawn` the worker with `context.online`.
  - Triggers (each sends `Snapshot(local docs)` then `Sync`): Home shown with the reader-hub library selected (startup, library switch, back from reader), a Reader of a reader-hub document closed (after `Reader::quit` synced its info), `SetStatus` on a reader-hub document, the "Synchroniser" entry. `PrepareSuspend` with a reader-hub document open sends `Snapshot` only.
  - `SetOpen(Some(id))` when a Reader opens a reader-hub document, `SetOpen(None)` on close.
  - `WantWifi(b)` → `Event::SetWifi(b)` (app); the emulator treats itself as online. `DeviceEvent::NetUp` → `Command::NetUp`.
  - `Applied(plan, manifest)` → in Home: for each download, `add_document` with an `Info` built from the manifest (title, author = authors joined or site, `added` from `added_at`, `file.path` = flat name, kind "epub"); `remove` for deletions; `set_status` for `apply_status`; for `apply_position`, convert with `adapters::epub::to_native` and store it as the reading state's `current_page`; `set_virtual_dirs` from the manifest's libraries and ranks; refresh the shelf.
  - Status line: when the reader-hub library is selected, the bottom bar's library label shows the latest `StatusLine` instead of "name (N items)"; tapping it still opens `LibraryMenu`, which gains "Synchroniser" first.
- [ ] **Step 1: Write the failing tests** for `adapters/plato.rs`: `info_from_manifest_document`, `local_doc_from_reader_info` (None → New, finished → Finished, else Reading with `adapters::epub::to_protocol` position).
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub::adapters::plato` → FAIL.
- [ ] **Step 3: Implement** the glue and the wiring.
- [ ] **Step 4: Verify in the emulator** against the local stack started by reader-hub's `dev/stack/up.sh` (Task 5b), `Settings.toml` holding the `[reader-hub]` section it prints: start with `tools/emu-start.sh`, take screenshots with `tools/emu shot` and look at them: (a) the shelf shows the two documents under a "Readeck" directory with the status line "Synchronisé à …"; (b) open one, page forward three times, go back → reader-hub's state shows the new position (sync again: the manifest position_write_id is the device's); (c) long-press → Mark As → Finished → Readeck's API shows the bookmark archived; (d) archive a bookmark through Readeck's API, tap the status line → "Synchroniser" → it disappears; (e) stop reader-hub, sync → "Serveur injoignable", nothing deleted. Attach the screenshots' descriptions to the PR.
- [ ] **Step 5: Commit** `feat(reader-hub): wire sync into Plato`, branch `rh-6-wiring`, draft PR against `rh-5-worker`.

### Task 6b: End-to-end scenarios — Readeck, reader-hub and reader-kobo, all real *(Gabriel's request; run by hand)*

**Files:**
- Create: `tools/e2e/run.py` (scenarios), `tools/e2e/README.md` (how to run, what each scenario proves)
- Modify: `crates/emulator/src/control.rs` (one read-only command `state` returning JSON: current view kind — home or reader —, open document path and page, the home view's visible titles, the status-line text), `tools/emu` (pass-through)

**Interfaces:**
- `tools/e2e/run.py [SCENARIO…]`: starts reader-hub's stack (`$READER_HUB_DIR/dev/stack/up.sh`, current state of that repository), writes a fresh emulator `Settings.toml` with the `[reader-hub]` section and an empty library dir under `target/e2e/`, builds and starts the emulator from the current working tree (`tools/emu-start.sh`), runs the scenarios in order, saves a screenshot after each step under `target/e2e/shots/<scenario>/`, stops everything (unless `--keep`), exits non-zero on the first failed assertion. Assertions use `tools/emu state`, the client's state file and library dir, reader-hub's answers, and Readeck's API — never pixels.
- Scenarios:
  - `first_sync`: after start, the status line reads "Synchronisé à …" and the three titles are listed under "Readeck".
  - `read_then_close`: open the first article, page forward twice, go back → Readeck's `read_progress` for it is > 0 within the bound.
  - `finish_archives`: open an article, page forward until past the last page → back on the list, Readeck shows it archived, and after the next sync it is no longer listed.
  - `mark_new_from_menu`: long-press a listed article → Mark As → New → no error, still listed, Readeck `read_progress` 0.
  - `archived_elsewhere`: archive a bookmark through Readeck's API, tap the status line → "Synchroniser" → it disappears from the list.
  - `added_elsewhere`: add a fourth local article as a bookmark through Readeck's API, sync → it appears.
  - `offline`: stop reader-hub, sync → status "Serveur injoignable", nothing removed from the list; restart it, sync → "Synchronisé à …".

- [ ] **Step 1:** Add the `state` control command (with a unit-free smoke check: `tools/emu state` returns valid JSON on the home view) and the scenarios.
- [ ] **Step 2:** Run `tools/e2e/run.py` → all scenarios pass; look at the screenshots of each scenario and describe them in the PR.
- [ ] **Step 3:** Commit `test: end-to-end scenarios across Readeck, reader-hub and reader-kobo`, branch `rh-6b-e2e`, draft PR against `rh-6-wiring`.

### Task 7: Packaging for the Kobo

**Files:**
- Modify: `dist.sh` (ship `css/epub-user.css`), `README.md` (reader-kobo intro, credits to Plato and thataboy, install and `[reader-hub]` settings, `Settings.toml` example with `ignore-document-css = true`), `doc/BUILD.md` (host dev: `tools/dev-env.sh`, `tools/emu-start.sh`, `tools/emu`)
- Create: `css/epub-user.css` (the Readeck info-box stylesheet, from `/tmp/claude-1000/-home-gaugendre-Projects-github-com/e037cf49-912f-4860-81f6-cbb8ef163c13/scratchpad/epub-user.css`), `contrib/nickelmenu-reader-hub` (`menu_item : main : Reader hub : cmd_spawn : quiet : exec /mnt/onboard/.adds/reader-kobo/plato.sh`)

- [ ] **Step 1:** Add the files above; check `git check-ignore css/epub-user.css` is empty (force-add if the user stylesheet is ignored).
- [ ] **Step 2:** Cross-build with the koxtoolchain set up in the scratchpad (`/tmp/claude-1000/-home-gaugendre-Projects-github-com/e037cf49-912f-4860-81f6-cbb8ef163c13/scratchpad/tc4`, see `scratchpad/thataboy-build.log` for the exact environment) using `./build.sh` then `./dist.sh`; run the off-device checks (ARM EABI5 hard-float, max GLIBC ≤ 2.18, NEEDED libs present, `.note.ABI-tag` stripped).
- [ ] **Step 3:** Commit `chore: package reader-kobo for the Kobo`, branch `rh-7-dist`, draft PR against `rh-6b-e2e`. The controller installs the dist on the device and asks Gabriel for the device token and an on-device test.
