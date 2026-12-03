//! Runs the sync on its own thread: Plato sends commands, the worker answers with notices.

use super::adapters::epub;
use super::adapters::store::{JsonFileStore, STATE_FILE};
use super::adapters::wire::HttpHub;
use super::domain::adopt::{adopt, downloads};
use super::domain::file_name;
use super::domain::ports::{Hub, HubError, StateStore};
use super::domain::queue::{ack_saves, record_local, record_save};
use super::domain::types::{
    Batch, ClientState, LocalDoc, LocalStatus, NativeDoc, NativePlan, Position, Reply, SaveRequest,
    SyncOutcome, SyncResult,
};
use crate::document::epub::EpubDocument;
use crate::document::Document;
use crate::settings::ReaderHubSettings;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The worker's delays.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    /// How long a sync waits for Wi-Fi it asked for.
    pub wifi_wait: Duration,
    /// The download progress is shown at most this often: each change repaints the status line.
    pub progress_every: Duration,
    /// A sync shows its elapsed seconds once it has lasted this long.
    pub show_after: Duration,
    /// The elapsed seconds are refreshed this often.
    pub tick: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            wifi_wait: Duration::from_secs(45),
            progress_every: Duration::from_secs(2),
            show_after: Duration::from_secs(10),
            tick: Duration::from_secs(2),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// `manual`: asked by the reader, not by an event. `may_ask_wifi`: the Wi-Fi position lets
    /// automatic syncs turn Wi-Fi on if the server can't be reached for lack of a network (a
    /// manual sync always may); only then does a failed wait pause automatic syncs.
    Sync { manual: bool, may_ask_wifi: bool },
    /// Wi-Fi came up: ends a running Wi-Fi wait, or lifts the pause. `may_ask_wifi` as in `Sync`.
    NetUp { may_ask_wifi: bool },
    /// The Wi-Fi mode changed: lifts the pause. `may_ask_wifi` as in `Sync`, for the new mode.
    ModeChanged { may_ask_wifi: bool },
    /// The device is going to sleep: a Wi-Fi wait, running or about to start, ends at once,
    /// without pausing. Nothing otherwise.
    Interrupt,
    /// Plato's current view of the reader-hub documents.
    Snapshot(Vec<NativeDoc>),
    /// Save this link to Readeck at the next sync.
    Save(String),
}

/// The ID of the document open on screen, if any: set by the UI thread as it opens and
/// closes it, read by the worker as late as it can.
pub type Open = Arc<Mutex<Option<String>>>;

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    Status(StatusLine),
    /// The sync needs the network (`on`) or no longer does. Always in pairs; `manual` is the
    /// sync's trigger.
    WantWifi { on: bool, manual: bool },
    /// A reply was adopted: Plato applies the plan and refreshes from the manifest.
    Applied(NativePlan, Reply),
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatusLine {
    /// Seconds since the sync started, once it has lasted a while.
    Syncing(Option<u64>),
    /// Waiting for the Wi-Fi the sync asked for; same seconds as `Syncing`.
    Connecting(Option<u64>),
    /// Files fetched in this pass, failures included, out of `total`.
    Downloading { done: usize, total: usize },
    /// Local time, like "19 h 26".
    SyncedAt(String),
    /// Updates still queued.
    Offline(usize),
    /// Automatic syncs are paused after a failed Wi-Fi wait; updates still queued.
    Paused(usize),
    /// Wi-Fi is off and there is no network; updates still queued.
    WifiOff(usize),
    /// The device went to sleep during the Wi-Fi wait; updates still queued.
    Interrupted(usize),
    Unreachable,
    Unauthorized,
    /// The sync went through but the server refused saving links to Readeck: why.
    SaveRefused(String),
}

impl fmt::Display for StatusLine {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            StatusLine::Syncing(None) => write!(f, "Synchronisation…"),
            StatusLine::Syncing(Some(s)) => write!(f, "Synchronisation… {s} s"),
            StatusLine::Connecting(None) => write!(f, "Connexion au Wi-Fi…"),
            StatusLine::Connecting(Some(s)) => write!(f, "Connexion au Wi-Fi… {s} s"),
            StatusLine::Downloading { done, total } => write!(f, "Téléchargement {done}/{total}"),
            StatusLine::SyncedAt(t) => write!(f, "Synchronisé à {t}"),
            StatusLine::Offline(n) => write!(f, "Hors ligne · {n} en attente"),
            StatusLine::Paused(n) => write!(f, "En pause · {n} en attente"),
            StatusLine::WifiOff(n) => write!(f, "Wi-Fi éteint · {n} en attente"),
            StatusLine::Interrupted(n) => write!(f, "Interrompue · {n} en attente"),
            StatusLine::Unreachable => write!(f, "Serveur injoignable"),
            StatusLine::Unauthorized => write!(f, "Jeton refusé"),
            StatusLine::SaveRefused(e) => write!(f, "Ajout à Readeck refusé : {e}"),
        }
    }
}

/// Starts the worker with the real server and state file.
pub fn spawn(
    settings: ReaderHubSettings,
    open: Open,
    notices: impl Fn(Notice) + Send + Sync + 'static,
) -> Sender<Command> {
    let store = JsonFileStore {
        path: settings.library_path.join(STATE_FILE),
    };
    let dir = settings.library_path.clone();
    let hub = move || HttpHub::new(&settings.url, &settings.token);
    spawn_with(hub, store, dir, open, Timing::default(), notices)
}

/// `hub` is built on the worker thread.
pub(crate) fn spawn_with<H: Hub>(
    hub: impl FnOnce() -> H + Send + 'static,
    store: impl StateStore + Send + 'static,
    dir: PathBuf,
    open: Open,
    timing: Timing,
    notices: impl Fn(Notice) + Send + Sync + 'static,
) -> Sender<Command> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        if let Err(e) = fs::create_dir_all(&dir) {
            eprintln!("reader-hub: can't create {}: {}", dir.display(), e);
        }
        let mut w = Worker {
            state: store.load(),
            hub: hub(),
            store,
            positions: Positions {
                dir: dir.clone(),
                memo: HashMap::new(),
            },
            dir,
            open,
            timing,
            notify: Arc::new(notices),
            ticker: None,
            paused: false,
            rx,
        };
        w.run();
    });
    tx
}

struct Worker<H, S, F> {
    hub: H,
    store: S,
    dir: PathBuf,
    positions: Positions,
    state: ClientState,
    open: Open,
    timing: Timing,
    notify: Arc<F>,
    /// Shows the elapsed time while a sync runs.
    ticker: Option<Ticker>,
    /// Automatic syncs that may ask for Wi-Fi send nothing after a failed Wi-Fi wait; never
    /// saved, so a restart lifts it.
    paused: bool,
    rx: Receiver<Command>,
}

/// What the sync is doing, as the ticker sees it.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Syncing,
    Connecting,
    /// Shows its own progress: no elapsed time.
    Downloading,
    /// The ticker stops.
    Done,
}

/// Republishes the current phase with the elapsed time every `tick` once `show_after` has
/// passed. Publishes only under the phase lock, and dropping it sets `Phase::Done` and joins
/// the thread: nothing is published after the drop, even when unwinding from a panic.
struct Ticker {
    start: Instant,
    phase: Arc<(Mutex<Phase>, Condvar)>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Ticker {
    fn start(start: Instant, timing: Timing, notify: Arc<impl Fn(Notice) + Send + Sync + 'static>) -> Ticker {
        let phase = Arc::new((Mutex::new(Phase::Syncing), Condvar::new()));
        let shared = phase.clone();
        let Timing { show_after, tick, .. } = timing;
        let thread = thread::spawn(move || {
            let (lock, wake) = &*shared;
            let mut next = start + show_after;
            let mut current = lock.lock().unwrap();
            while *current != Phase::Done {
                let left = next.saturating_duration_since(Instant::now());
                if !left.is_zero() {
                    current = wake.wait_timeout(current, left).unwrap().0;
                    continue;
                }
                if let Some(status) = current.status(Some(start.elapsed().as_secs())) {
                    notify(Notice::Status(status));
                }
                next = Instant::now() + tick;
            }
        });
        Ticker { start, phase, thread: Some(thread) }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        // Poisoned by a panic while publishing: still stop the thread, don't panic again.
        *self.phase.0.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Done;
        self.phase.1.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Phase {
    fn status(self, elapsed: Option<u64>) -> Option<StatusLine> {
        match self {
            Phase::Syncing => Some(StatusLine::Syncing(elapsed)),
            Phase::Connecting => Some(StatusLine::Connecting(elapsed)),
            Phase::Downloading | Phase::Done => None,
        }
    }
}

impl<H: Hub, S: StateStore, F: Fn(Notice) + Send + Sync + 'static> Worker<H, S, F> {
    /// Commands are read only between passes and during the Wi-Fi wait: those sent while a
    /// batch is in flight wait in the channel, so `record_local` never runs between
    /// taking a batch and the adoption of its reply.
    fn run(&mut self) {
        while let Ok(cmd) = self.rx.recv() {
            let mut next = self.handle(cmd);
            while let Some(ask) = next {
                self.sync(ask);
                // Syncs received meanwhile coalesce into one more pass.
                next = None;
                while let Ok(cmd) = self.rx.try_recv() {
                    next = merge(next, self.handle(cmd));
                }
            }
        }
    }

    /// Applies a command; `Some` if it asks for a sync.
    fn handle(&mut self, cmd: Command) -> Option<Ask> {
        match cmd {
            Command::Sync { manual: false, may_ask_wifi: true } if self.paused => {
                (self.notify)(Notice::Status(StatusLine::Paused(self.queued())));
            }
            // With Wi-Fi off there is no pause: the sync only tries the request.
            Command::Sync { manual, may_ask_wifi } => {
                self.paused = false;
                return Some(Ask { manual, may_ask_wifi });
            }
            Command::NetUp { may_ask_wifi } if self.paused => {
                self.paused = false;
                return Some(Ask { manual: false, may_ask_wifi });
            }
            Command::NetUp { .. } => {}
            Command::ModeChanged { may_ask_wifi: true } => {
                self.paused = false;
                return Some(Ask { manual: false, may_ask_wifi: true });
            }
            Command::ModeChanged { may_ask_wifi: false } => {
                let n = self.queued();
                if std::mem::take(&mut self.paused) || n > 0 {
                    (self.notify)(Notice::Status(StatusLine::WifiOff(n)));
                }
            }
            Command::Interrupt => {}
            Command::Snapshot(docs) => {
                let docs: Vec<LocalDoc> = docs.iter().map(|d| self.local_doc(d)).collect();
                record_local(&mut self.state, &docs);
                self.save();
            }
            Command::Save(url) => {
                record_save(&mut self.state, &url);
                self.save();
            }
        }
        None
    }

    /// Posts first: Wi-Fi is asked for only if the server can't be reached for lack of a network.
    fn sync(&mut self, mut ask: Ask) {
        let start = Instant::now();
        (self.notify)(Notice::Status(StatusLine::Syncing(None)));
        self.ticker = Some(Ticker::start(start, self.timing, self.notify.clone()));
        let trigger = |ask: Ask| if ask.manual { "manual" } else { "auto" };
        eprintln!(
            "reader-hub: {} sync {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            trigger(ask)
        );
        let mut asked = false;
        let mut interrupted = false;
        let (result, error) = match self.post() {
            Some(done) => done,
            None if !ask.manual && !ask.may_ask_wifi => self.finish_offline(ask, Some(HubError::NoNetwork)),
            None => {
                asked = true;
                (self.notify)(Notice::WantWifi { on: true, manual: ask.manual });
                self.enter(Phase::Connecting);
                match self.wait_for_wifi(&mut ask) {
                    WaitEnd::NetUp => {
                        self.enter(Phase::Syncing);
                        match self.post() {
                            Some(done) => done,
                            None => {
                                self.finish(SyncResult::Unreachable, StatusLine::Unreachable);
                                (SyncResult::Unreachable, Some(HubError::NoNetwork))
                            }
                        }
                    }
                    WaitEnd::GaveUp => self.finish_offline(ask, None),
                    // Stored as Offline: older builds can't read a new result in the state file.
                    WaitEnd::Interrupted => {
                        interrupted = true;
                        self.finish(SyncResult::Offline, StatusLine::Interrupted(self.queued()));
                        (SyncResult::Offline, None)
                    }
                }
            }
        };
        if asked {
            (self.notify)(Notice::WantWifi { on: false, manual: ask.manual });
        }
        eprintln!(
            "reader-hub: {} sync {}: {} after {} s, Wi-Fi {}{}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            trigger(ask),
            if interrupted { "Interrupted".to_string() } else { format!("{result:?}") },
            start.elapsed().as_secs(),
            if asked { "asked" } else { "not asked" },
            error.map(|e| format!(", {e:?}")).unwrap_or_default(),
        );
    }

    /// Shows `phase` at once: the Wi-Fi wait without a time, the request again with the
    /// elapsed time if it is already shown.
    fn enter(&self, phase: Phase) {
        let Some(t) = &self.ticker else { return };
        let mut current = t.phase.0.lock().unwrap();
        *current = phase;
        let elapsed = t.start.elapsed();
        let shown = (phase != Phase::Connecting && elapsed >= self.timing.show_after)
            .then(|| elapsed.as_secs());
        if let Some(status) = phase.status(shown) {
            (self.notify)(Notice::Status(status));
        }
    }

    /// Updates and links waiting for the next successful sync.
    fn queued(&self) -> usize {
        self.state.queue.len() + self.state.pending_links.len()
    }

    /// A manual sync shows `Offline`, an automatic one `Paused`, or `WifiOff` if it may not
    /// ask for Wi-Fi. Pauses automatic syncs unless Wi-Fi is off, even after a manual sync.
    fn finish_offline(&mut self, ask: Ask, error: Option<HubError>) -> (SyncResult, Option<HubError>) {
        let n = self.queued();
        let status = match (ask.manual, ask.may_ask_wifi) {
            (true, _) => StatusLine::Offline(n),
            (false, true) => StatusLine::Paused(n),
            (false, false) => StatusLine::WifiOff(n),
        };
        self.paused = ask.may_ask_wifi;
        self.finish(SyncResult::Offline, status);
        (SyncResult::Offline, error)
    }

    /// Waits for `NetUp`, handling the other commands; a pass has not started yet. The mode
    /// changes update `ask`.
    fn wait_for_wifi(&mut self, ask: &mut Ask) -> WaitEnd {
        let deadline = Instant::now() + self.timing.wifi_wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Command::NetUp { .. }) => return WaitEnd::NetUp,
                // An Interrupt sent while the request was failing lands here too.
                Ok(Command::Interrupt) => return WaitEnd::Interrupted,
                Ok(Command::ModeChanged { may_ask_wifi }) => {
                    ask.may_ask_wifi = may_ask_wifi;
                    // With Wi-Fi off, automatic syncs don't wait.
                    if !may_ask_wifi && !ask.manual {
                        return WaitEnd::GaveUp;
                    }
                }
                // A manual sync makes the pass manual: Wi-Fi is taken again as an explicit
                // use, which forces a scan.
                Ok(Command::Sync { manual: true, .. }) if !ask.manual => {
                    ask.manual = true;
                    (self.notify)(Notice::WantWifi { on: false, manual: false });
                    (self.notify)(Notice::WantWifi { on: true, manual: true });
                }
                // This very pass will carry everything queued so far.
                Ok(Command::Sync { .. }) => {}
                Ok(cmd) => {
                    self.handle(cmd);
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return WaitEnd::GaveUp,
            }
        }
    }

    /// `None` for lack of a network, nothing finished; otherwise the finished outcome.
    fn post(&mut self) -> Option<(SyncResult, Option<HubError>)> {
        let held = self.state.manifest.as_ref().map(|m| self.held(m)).unwrap_or_default();
        let batch = Batch {
            updates: self.state.queue.clone(),
            held: held.clone(),
            saves: self
                .state
                .pending_links
                .iter()
                .map(|(url, id)| SaveRequest { id: id.clone(), url: url.clone() })
                .collect(),
        };
        let mut reply = match self.hub.sync(&batch) {
            Ok(r) => r,
            Err(HubError::NoNetwork) => return None,
            Err(HubError::Unauthorized) => {
                self.finish(SyncResult::Unauthorized, StatusLine::Unauthorized);
                return Some((SyncResult::Unauthorized, Some(HubError::Unauthorized)));
            }
            Err(e @ (HubError::Unreachable | HubError::Incomplete)) => {
                self.finish(SyncResult::Unreachable, StatusLine::Unreachable);
                return Some((SyncResult::Unreachable, Some(e)));
            }
        };
        let sent: Vec<String> = batch.updates.into_iter().map(|u| u.id).collect();
        let refused = ack_saves(&mut self.state, &std::mem::take(&mut reply.saves));
        // A failed download is fetched next time; until then its document is not adopted.
        // The files on disk, not the saved manifest: a lost state file must not refetch them.
        self.download_all(&downloads(&reply, &self.held(&reply), self.open().as_deref()));
        let held = self.held(&reply);
        let manifest = reply.clone();
        // Read last: a document opened during the downloads is still deferred.
        let open = self.open();
        let plan = adopt(&mut self.state, &sent, reply, &held, open.as_deref());
        self.save();
        let plan = NativePlan {
            apply_status: plan.apply_status,
            apply_position: plan
                .apply_position
                .iter()
                .filter_map(|(id, pos)| {
                    let version = &manifest.documents.iter().find(|d| &d.id == id)?.file;
                    let (offset, pages) = self.positions.to_native(id, version, pos)?;
                    Some((id.clone(), offset, pages))
                })
                .collect(),
        };
        (self.notify)(Notice::Applied(plan, manifest));
        let status = if refused.is_empty() {
            StatusLine::SyncedAt(chrono::Local::now().format("%-H h %M").to_string())
        } else {
            StatusLine::SaveRefused(refused.join(" ; "))
        };
        self.finish(SyncResult::Ok, status);
        Some((SyncResult::Ok, None))
    }

    /// Downloads `todo`, showing the progress at start, at the end, and at most every
    /// `timing.progress_every` in between.
    fn download_all(&self, todo: &[(String, String)]) {
        if todo.is_empty() {
            return;
        }
        self.enter(Phase::Downloading);
        let total = todo.len();
        let show = |done| (self.notify)(Notice::Status(StatusLine::Downloading { done, total }));
        show(0);
        let mut shown = Instant::now();
        for (i, (id, version)) in todo.iter().enumerate() {
            self.download(id, version);
            if i + 1 < total && shown.elapsed() >= self.timing.progress_every {
                show(i + 1);
                shown = Instant::now();
            }
        }
        show(total);
    }

    /// Downloads to a `.part` file renamed once complete; a failure is fetched next time.
    fn download(&self, id: &str, version: &str) {
        let name = self.dir.join(file_name(id, version));
        let mut part = name.clone().into_os_string();
        part.push(".part");
        if self.hub.fetch(version, part.as_ref()).is_err() || fs::rename(&part, &name).is_err() {
            let _ = fs::remove_file(&part);
        }
    }

    /// The documents of `m` whose file is in the library directory.
    fn held(&self, m: &Reply) -> BTreeMap<String, String> {
        m.documents
            .iter()
            .filter(|d| self.dir.join(file_name(&d.id, &d.file)).exists())
            .map(|d| (d.id.clone(), d.file.clone()))
            .collect()
    }

    /// `d` with a protocol position.
    fn local_doc(&mut self, d: &NativeDoc) -> LocalDoc {
        let server = self
            .state
            .manifest
            .as_ref()
            .and_then(|m| m.documents.iter().find(|s| s.id == d.id))
            .map(|s| &s.state.position);
        let position = match (d.status, d.offset) {
            (LocalStatus::Reading, Some(offset)) => {
                self.positions.to_protocol(&d.id, &d.version, offset, server)
            }
            _ => None,
        };
        LocalDoc {
            id: d.id.clone(),
            status: d.status,
            position,
        }
    }

    fn open(&self) -> Option<String> {
        self.open.lock().unwrap().clone()
    }

    /// Records the outcome (read by tools/e2e) and shows it, the ticker stopped.
    fn finish(&mut self, result: SyncResult, status: StatusLine) {
        // Joins the ticker before the final status.
        self.ticker = None;
        self.state.last_sync = Some(SyncOutcome {
            at: chrono::Local::now().to_rfc3339(),
            result,
        });
        self.save();
        (self.notify)(Notice::Status(status));
    }

    fn save(&self) {
        if let Err(e) = self.store.save(&self.state) {
            eprintln!("reader-hub: can't save the state: {}", e);
        }
    }
}

enum WaitEnd {
    NetUp,
    /// Out of time, or Wi-Fi switched off for an automatic pass.
    GaveUp,
    Interrupted,
}

/// What a sync was asked for; syncs coalesced into one pass are OR-ed.
#[derive(Clone, Copy)]
struct Ask {
    manual: bool,
    may_ask_wifi: bool,
}

fn merge(a: Option<Ask>, b: Option<Ask>) -> Option<Ask> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Ask {
            manual: a.manual || b.manual,
            may_ask_wifi: a.may_ask_wifi || b.may_ask_wifi,
        }),
        (a, b) => a.or(b),
    }
}

/// Converts positions with the documents' files in `dir`.
struct Positions {
    dir: PathBuf,
    /// The positions last converted or applied, by (document ID, file version):
    /// (native offset, protocol position). Spares opening the EPUB while the offset is
    /// unchanged, and reads an applied server position back exactly.
    memo: HashMap<(String, String), (usize, Position)>,
}

impl Positions {
    /// `server`: the document's server position, reported as is while Plato is still there.
    fn to_protocol(
        &mut self,
        id: &str,
        version: &str,
        offset: usize,
        server: Option<&Position>,
    ) -> Option<Position> {
        let key = (id.to_string(), version.to_string());
        if let Some((o, pos)) = self.memo.get(&key) {
            if *o == offset {
                return Some(pos.clone());
            }
        }
        // Byte offsets don't depend on the layout: the default one will do.
        let mut doc = EpubDocument::new(self.dir.join(file_name(id, version))).ok()?;
        let pos = server
            .filter(|s| s.file == version && epub::to_native(&mut doc, s) == Some(offset))
            .cloned()
            .or_else(|| epub::to_protocol(&mut doc, version, offset))?;
        self.memo.insert(key, (offset, pos.clone()));
        Some(pos)
    }

    /// (native offset, pages count) of `pos`. The shelf's progress is offset / pages count,
    /// both in bytes for an EPUB.
    fn to_native(&mut self, id: &str, version: &str, pos: &Position) -> Option<(usize, usize)> {
        let mut doc = EpubDocument::new(self.dir.join(file_name(id, version))).ok()?;
        let offset = epub::to_native(&mut doc, pos)?;
        let key = (id.to_string(), version.to_string());
        self.memo.insert(key, (offset, pos.clone()));
        Some((offset, doc.pages_count()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_hub::domain::fixtures::*;
    use crate::reader_hub::domain::ports::HubError;
    use crate::reader_hub::domain::queue::{record_local, record_save};
    use crate::reader_hub::domain::types::{Batch, ClientState, Kind, LocalStatus, SaveResult};
    use std::collections::{BTreeSet, VecDeque};
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Mutex};

    use crate::reader_hub::test_support::{manifest as fixture, TempDir, ARTICLE};

    #[derive(Default)]
    struct FakeHub {
        /// Replies in order; the fixture once they run out.
        replies: Mutex<VecDeque<Result<Reply, HubError>>>,
        sent: Mutex<Vec<Batch>>,
        /// Versions whose next download is cut mid-body.
        cut: Mutex<BTreeSet<String>>,
        /// Each sync signals the first sender, then waits on the receiver.
        gate: Option<(Sender<()>, Mutex<Receiver<()>>)>,
    }

    impl Hub for Arc<FakeHub> {
        fn sync(&self, batch: &Batch) -> Result<Reply, HubError> {
            self.sent.lock().unwrap().push(batch.clone());
            if let Some((entered, release)) = &self.gate {
                entered.send(()).unwrap();
                let _ = release.lock().unwrap().recv();
            }
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(fixture()))
        }

        fn fetch(&self, version: &str, dest: &Path) -> Result<(), HubError> {
            if self.cut.lock().unwrap().remove(version) {
                fs::write(dest, "half").unwrap();
                return Err(HubError::Unreachable);
            }
            fs::write(dest, format!("epub {version}")).unwrap();
            Ok(())
        }
    }

    impl StateStore for Arc<Mutex<ClientState>> {
        fn load(&self) -> ClientState {
            self.lock().unwrap().clone()
        }
        fn save(&self, state: &ClientState) -> io::Result<()> {
            *self.lock().unwrap() = state.clone();
            Ok(())
        }
    }

    struct Rig {
        tx: Sender<Command>,
        notices: Receiver<Notice>,
        hub: Arc<FakeHub>,
        store: Arc<Mutex<ClientState>>,
        open: Open,
        dir: TempDir,
    }

    fn rig(name: &str, state: ClientState, wait: Duration, hub: FakeHub) -> Rig {
        rig_every(name, state, wait, hub, Timing::default().progress_every)
    }

    /// `every`: the download progress interval.
    fn rig_every(name: &str, state: ClientState, wait: Duration, hub: FakeHub, every: Duration) -> Rig {
        let timing = Timing { wifi_wait: wait, progress_every: every, ..Timing::default() };
        rig_timing(name, state, hub, timing)
    }

    fn rig_timing(name: &str, state: ClientState, hub: FakeHub, timing: Timing) -> Rig {
        let dir = TempDir::new(name);
        let hub = Arc::new(hub);
        let store = Arc::new(Mutex::new(state));
        let (ntx, notices) = mpsc::channel();
        let fake = hub.clone();
        let open = Open::default();
        let tx = spawn_with(
            move || fake,
            store.clone(),
            dir.to_path_buf(),
            open.clone(),
            timing,
            move |n| {
                let _ = ntx.send(n);
            },
        );
        Rig {
            tx,
            notices,
            hub,
            store,
            open,
            dir,
        }
    }

    impl Rig {
        fn send(&self, c: Command) {
            self.tx.send(c).unwrap();
        }

        /// Stops the worker once it is idle; returns every notice it sent.
        fn finish(self) -> (Vec<Notice>, ClientState, Arc<FakeHub>, TempDir) {
            drop(self.tx);
            let notices = self.notices.iter().collect();
            let state = self.store.lock().unwrap().clone();
            (notices, state, self.hub, self.dir)
        }
    }

    fn statuses(notices: &[Notice]) -> Vec<StatusLine> {
        notices
            .iter()
            .filter_map(|n| match n {
                Notice::Status(StatusLine::SyncedAt(_)) => {
                    Some(StatusLine::SyncedAt(String::new()))
                }
                Notice::Status(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    fn plans(notices: &[Notice]) -> Vec<NativePlan> {
        notices
            .iter()
            .filter_map(|n| match n {
                Notice::Applied(p, _) => Some(p.clone()),
                _ => None,
            })
            .collect()
    }

    /// Doc "d" (file "v1") as Plato reads it.
    fn native(status: LocalStatus, offset: Option<usize>) -> Vec<NativeDoc> {
        vec![NativeDoc {
            id: "d".into(),
            version: "v1".into(),
            status,
            offset,
        }]
    }

    /// The protocol position of `offset` in `ARTICLE`.
    fn article_at(offset: usize) -> Position {
        epub::to_protocol(&mut EpubDocument::new(ARTICLE).unwrap(), "v1", offset).unwrap()
    }

    #[test]
    fn positions_convert_with_the_file() {
        let dir = TempDir::new("positions");
        fs::copy(ARTICLE, dir.join("d1-v1.epub")).unwrap();
        let mut p = Positions {
            dir: dir.to_path_buf(),
            memo: HashMap::new(),
        };
        let at = p.to_protocol("d1", "v1", 900, None).unwrap();
        assert_eq!(at, article_at(900));
        assert!(at.fraction > 0.0);

        // Same offset: the EPUB isn't opened again.
        fs::remove_file(dir.join("d1-v1.epub")).unwrap();
        assert_eq!(p.to_protocol("d1", "v1", 900, None), Some(at));
        assert_eq!(p.to_protocol("d1", "v1", 901, None), None);

        // An applied position reads back exactly, not requantized: nothing to send back.
        fs::copy(ARTICLE, dir.join("d1-v1.epub")).unwrap();
        let server = Position {
            format: 1,
            file: "v1".into(),
            spine: 0,
            fraction: 0.4321,
            approximate: false,
        };
        let (offset, pages) = p.to_native("d1", "v1", &server).unwrap();
        assert_eq!(pages, EpubDocument::new(ARTICLE).unwrap().pages_count());
        assert_eq!(p.to_protocol("d1", "v1", offset, None), Some(server.clone()));

        // Nothing memoized (after a restart): Plato still at the server's position reports it.
        let mut fresh = Positions {
            dir: dir.to_path_buf(),
            memo: HashMap::new(),
        };
        assert_eq!(fresh.to_protocol("d1", "v1", offset, Some(&server)), Some(server.clone()));
        let other = Position { file: "v0".into(), ..server };
        assert_ne!(fresh.to_protocol("d1", "v1", offset + 1, Some(&other)), Some(other));
    }

    const WIFI_WAIT: Duration = Duration::from_secs(45);
    const AUTO: Command = Command::Sync { manual: false, may_ask_wifi: true };
    const MANUAL: Command = Command::Sync { manual: true, may_ask_wifi: true };
    const AUTO_NO_WIFI: Command = Command::Sync { manual: false, may_ask_wifi: false };
    const MANUAL_WIFI_OFF: Command = Command::Sync { manual: true, may_ask_wifi: false };
    const NET_UP: Command = Command::NetUp { may_ask_wifi: true };

    /// The hub answers "no network" first.
    fn offline_hub() -> FakeHub {
        offline_hub_n(1)
    }

    fn offline_hub_n(n: usize) -> FakeHub {
        let hub = FakeHub::default();
        for _ in 0..n {
            hub.replies.lock().unwrap().push_back(Err(HubError::NoNetwork));
        }
        hub
    }

    fn asked_wifi(notices: &[Notice]) -> bool {
        notices.iter().any(|n| matches!(n, Notice::WantWifi { .. }))
    }

    fn synced() -> StatusLine {
        StatusLine::SyncedAt(String::new())
    }

    fn downloading(done: usize, total: usize) -> StatusLine {
        StatusLine::Downloading { done, total }
    }

    #[test]
    fn download_progress_is_throttled() {
        let r = rig_every(
            "progress",
            ClientState::default(),
            WIFI_WAIT,
            FakeHub::default(),
            Duration::ZERO,
        );
        r.send(AUTO);
        let (notices, ..) = r.finish();
        assert_eq!(
            statuses(&notices),
            vec![
                StatusLine::Syncing(None),
                downloading(0, 2),
                downloading(1, 2),
                downloading(2, 2),
                synced()
            ]
        );
    }

    #[test]
    fn no_progress_without_downloads() {
        let mut s = ClientState::default();
        s.manifest = Some(fixture());
        let r = rig("no-progress", s, WIFI_WAIT, FakeHub::default());
        for f in ["d1-v1.epub", "d2-v2.epub"] {
            fs::write(r.dir.join(f), "epub").unwrap();
        }
        r.send(AUTO);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap()[0].held.len(), 2);
        assert_eq!(statuses(&notices), vec![StatusLine::Syncing(None), synced()]);
    }

    /// A client holding doc "d" with one finished-reading update queued.
    fn queued() -> ClientState {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        s
    }

    #[test]
    fn status_line_is_french() {
        assert_eq!(StatusLine::Syncing(None).to_string(), "Synchronisation…");
        assert_eq!(StatusLine::Syncing(Some(14)).to_string(), "Synchronisation… 14 s");
        assert_eq!(StatusLine::Connecting(None).to_string(), "Connexion au Wi-Fi…");
        assert_eq!(
            StatusLine::Connecting(Some(12)).to_string(),
            "Connexion au Wi-Fi… 12 s"
        );
        assert_eq!(
            StatusLine::SyncedAt("19 h 26".into()).to_string(),
            "Synchronisé à 19 h 26"
        );
        assert_eq!(
            StatusLine::Offline(3).to_string(),
            "Hors ligne · 3 en attente"
        );
        assert_eq!(StatusLine::Paused(3).to_string(), "En pause · 3 en attente");
        assert_eq!(StatusLine::WifiOff(3).to_string(), "Wi-Fi éteint · 3 en attente");
        assert_eq!(StatusLine::Interrupted(3).to_string(), "Interrompue · 3 en attente");
        assert_eq!(StatusLine::Unreachable.to_string(), "Serveur injoignable");
        assert_eq!(
            StatusLine::SaveRefused("Lien non pris en charge".into()).to_string(),
            "Ajout à Readeck refusé : Lien non pris en charge"
        );
        assert_eq!(StatusLine::Unauthorized.to_string(), "Jeton refusé");
        assert_eq!(
            StatusLine::Downloading { done: 3, total: 12 }.to_string(),
            "Téléchargement 3/12"
        );
        assert_eq!(file_name("d1", "0123456789abcdef"), "d1-0123456789ab.epub");
        assert_eq!(file_name("d1", "v1"), "d1-v1.epub");
    }

    #[test]
    fn online_sync_never_asks_wifi() {
        let r = rig("posts", reading(), WIFI_WAIT, FakeHub::default());
        r.send(Command::Snapshot(native(LocalStatus::Finished, None)));
        r.send(AUTO);
        let (notices, state, hub, dir) = r.finish();

        let sent = hub.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].updates.len(), 1);
        assert_eq!(sent[0].updates[0].kind, Kind::MarkRead);
        assert!(sent[0].held.is_empty());
        assert!(state.queue.is_empty());
        assert_eq!(state.manifest, Some(fixture()));

        let plan = notices.iter().find_map(|n| match n {
            Notice::Applied(p, m) => Some((p.clone(), m.clone())),
            _ => None,
        });
        let (_, manifest) = plan.expect("Applied notice");
        assert_eq!(manifest, fixture());
        assert_eq!(
            fs::read_to_string(dir.join("d1-v1.epub")).unwrap(),
            "epub v1"
        );
        assert_eq!(
            fs::read_to_string(dir.join("d2-v2.epub")).unwrap(),
            "epub v2"
        );
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), downloading(0, 2), downloading(2, 2), synced()]
        );
        assert!(!asked_wifi(&notices));
    }

    #[test]
    fn saves_are_sent_until_answered() {
        let mut s = ClientState::default();
        record_save(&mut s, "https://a.example/");
        let first = s.pending_links["https://a.example/"].clone();
        let hub = FakeHub::default();
        let answered = |saves| Ok(Reply { saves, ..fixture() });
        // Not answered (an older server, or a transient Readeck error), then the first is
        // refused; the fixture's reply answers none.
        hub.replies.lock().unwrap().push_back(answered(vec![]));
        hub.replies
            .lock()
            .unwrap()
            .push_back(answered(vec![SaveResult {
                id: first.clone(),
                error: Some("Lien non pris en charge".into()),
            }]));
        let r = rig("saves", s, WIFI_WAIT, hub);
        r.send(Command::Save("https://b.example/".into()));
        // One pass at a time: syncs sent together coalesce.
        let mut ends = vec![];
        for _ in 0..3 {
            r.send(AUTO);
            loop {
                if let Notice::Status(s @ (StatusLine::SyncedAt(_) | StatusLine::SaveRefused(_))) =
                    r.notices.recv().unwrap()
                {
                    ends.push(s);
                    break;
                }
            }
        }
        let (_, state, hub, _dir) = r.finish();

        let sent = hub.sent.lock().unwrap().clone();
        let urls = |b: &Batch| b.saves.iter().map(|q| q.url.clone()).collect::<Vec<_>>();
        assert_eq!(urls(&sent[0]), ["https://a.example/", "https://b.example/"]);
        assert_eq!(sent[1].saves, sent[0].saves);
        assert_eq!(sent[2].saves, sent[0].saves[1..]);
        assert_eq!(
            state.pending_links,
            BTreeMap::from([("https://b.example/".to_string(), sent[2].saves[0].id.clone())])
        );
        assert!(
            state.manifest.unwrap().saves.is_empty(),
            "not kept in the stored manifest"
        );
        // A refusal is shown once, in place of the sync time.
        assert!(matches!(ends[0], StatusLine::SyncedAt(_)));
        assert_eq!(
            ends[1],
            StatusLine::SaveRefused("Lien non pris en charge".into())
        );
        assert!(matches!(ends[2], StatusLine::SyncedAt(_)));
    }

    #[test]
    fn offline_count_includes_saves() {
        let mut s = queued();
        record_save(&mut s, "https://a.example/");
        let r = rig("offline-saves", s, Duration::ZERO, offline_hub());
        r.send(AUTO);
        let (notices, ..) = r.finish();
        assert!(statuses(&notices).contains(&StatusLine::Paused(2)));
    }

    #[test]
    fn worker_keeps_queue_on_truncated_body() {
        let hub = FakeHub::default();
        hub.replies
            .lock()
            .unwrap()
            .push_back(Err(HubError::Incomplete));
        let before = queued();
        let r = rig("truncated", before.clone(), WIFI_WAIT, hub);
        r.send(AUTO);
        let (notices, state, _, _dir) = r.finish();
        assert_eq!(state.queue, before.queue);
        assert_eq!(state.docs, before.docs);
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), StatusLine::Unreachable]
        );
        assert!(!notices.iter().any(|n| matches!(n, Notice::Applied(..))));
    }

    #[test]
    fn worker_reports_unauthorized_on_401() {
        let hub = FakeHub::default();
        hub.replies
            .lock()
            .unwrap()
            .push_back(Err(HubError::Unauthorized));
        let before = queued();
        let r = rig("unauthorized", before.clone(), WIFI_WAIT, hub);
        r.send(AUTO);
        let (notices, state, _, _dir) = r.finish();
        assert_eq!(state.queue, before.queue);
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), StatusLine::Unauthorized]
        );
    }

    #[test]
    fn worker_gives_up_without_network() {
        let r = rig("offline", queued(), Duration::from_millis(20), offline_hub());
        // Ignored: no wait is running.
        r.send(NET_UP);
        r.send(AUTO);
        // The sender stays alive: only the bounded wait can end the pass.
        let mut notices = vec![];
        while notices.last() != Some(&Notice::WantWifi { on: false, manual: false }) {
            let n = r.notices.recv_timeout(Duration::from_secs(5));
            notices.push(n.expect("the Wi-Fi wait is bounded"));
        }
        assert_eq!(
            notices,
            vec![
                Notice::Status(StatusLine::Syncing(None)),
                Notice::WantWifi { on: true, manual: false },
                Notice::Status(StatusLine::Connecting(None)),
                Notice::Status(StatusLine::Paused(1)),
                Notice::WantWifi { on: false, manual: false },
            ]
        );
        let (rest, state, hub, _dir) = r.finish();
        assert!(rest.is_empty());
        assert_eq!(hub.sent.lock().unwrap().len(), 1);
        assert_eq!(state.queue.len(), 1);
    }

    #[test]
    fn no_network_asks_wifi_then_syncs_on_netup() {
        let r = rig("netup", queued(), WIFI_WAIT, offline_hub());
        r.send(AUTO);
        r.send(NET_UP);
        let (notices, state, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert_eq!(notices[1], Notice::WantWifi { on: true, manual: false });
        assert_eq!(notices.last(), Some(&Notice::WantWifi { on: false, manual: false }));
        assert_eq!(
            statuses(&notices),
            vec![
                StatusLine::Syncing(None),
                StatusLine::Connecting(None),
                StatusLine::Syncing(None),
                downloading(0, 2),
                downloading(2, 2),
                synced()
            ]
        );
        assert!(state.queue.is_empty());
    }

    #[test]
    fn no_network_without_right_to_ask_ends_at_once() {
        let r = rig("no-right", queued(), WIFI_WAIT, offline_hub());
        r.send(AUTO_NO_WIFI);
        let (notices, ..) = r.finish();
        assert!(!asked_wifi(&notices));
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), StatusLine::WifiOff(1)]
        );
    }

    /// Waits until `status` is published.
    fn wait_for(r: &Rig, status: StatusLine) {
        loop {
            let n = r.notices.recv_timeout(Duration::from_secs(5)).expect("a status");
            if statuses(&[n]) == [status.clone()] {
                return;
            }
        }
    }

    fn sent(r: &Rig) -> usize {
        r.hub.sent.lock().unwrap().len()
    }

    /// A rig whose first auto sync ended paused.
    fn paused(name: &str) -> Rig {
        let r = rig(name, queued(), Duration::from_millis(20), offline_hub());
        r.send(AUTO);
        wait_for(&r, StatusLine::Paused(1));
        r
    }

    #[test]
    fn offline_pauses_auto_syncs() {
        let r = paused("pause");
        r.send(AUTO);
        wait_for(&r, StatusLine::Paused(1));
        assert_eq!(sent(&r), 1);
        r.send(NET_UP);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert_eq!(statuses(&notices).last(), Some(&synced()));
    }

    #[test]
    fn wifi_off_never_pauses() {
        let r = rig("wifi-off", queued(), WIFI_WAIT, offline_hub_n(2));
        r.send(AUTO_NO_WIFI);
        wait_for(&r, StatusLine::WifiOff(1));
        r.send(AUTO_NO_WIFI);
        wait_for(&r, StatusLine::WifiOff(1));
        // A radio still connected is used.
        r.send(AUTO_NO_WIFI);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 3);
        assert_eq!(statuses(&notices).last(), Some(&synced()));
        assert!(!asked_wifi(&notices));
    }

    #[test]
    fn mode_change_to_off_ends_the_wait() {
        // The wait would outlast the test's patience: only the mode change ends it.
        let r = rig("mode-in-wait", queued(), WIFI_WAIT, offline_hub_n(2));
        r.send(AUTO);
        wait_for(&r, StatusLine::Connecting(None));
        r.send(Command::ModeChanged { may_ask_wifi: false });
        r.send(AUTO_NO_WIFI);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert_eq!(
            notices,
            vec![
                Notice::Status(StatusLine::WifiOff(1)),
                Notice::WantWifi { on: false, manual: false },
                Notice::Status(StatusLine::Syncing(None)),
                Notice::Status(StatusLine::WifiOff(1)),
            ]
        );
    }

    #[test]
    fn manual_sync_lifts_pause() {
        let r = paused("manual-lifts");
        r.send(MANUAL);
        wait_for(&r, synced());
        assert_eq!(sent(&r), 2);
    }

    #[test]
    fn manual_offline_shows_offline_and_pauses() {
        let r = rig("manual-offline", queued(), Duration::from_millis(20), offline_hub_n(2));
        r.send(MANUAL);
        wait_for(&r, StatusLine::Offline(1));
        r.send(AUTO);
        wait_for(&r, StatusLine::Paused(1));
        assert_eq!(sent(&r), 1);
        // With Wi-Fi off, an automatic sync only tries the request.
        r.send(AUTO_NO_WIFI);
        wait_for(&r, StatusLine::WifiOff(1));
        assert_eq!(sent(&r), 2);
    }

    #[test]
    fn manual_offline_with_wifi_off_does_not_pause() {
        let r = rig("manual-offline-off", queued(), Duration::from_millis(20), offline_hub_n(2));
        r.send(MANUAL_WIFI_OFF);
        wait_for(&r, StatusLine::Offline(1));
        // No pause to lift: a radio connected meanwhile starts no sync.
        r.send(Command::NetUp { may_ask_wifi: false });
        r.send(AUTO_NO_WIFI);
        wait_for(&r, StatusLine::WifiOff(1));
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert!(notices.is_empty());
    }

    #[test]
    fn net_up_lifting_a_pause_follows_the_position() {
        let r = rig("netup-off", queued(), Duration::from_millis(20), offline_hub_n(2));
        r.send(AUTO);
        wait_for(&r, StatusLine::Paused(1));
        // The radio got connected, then the position went to Off before the worker saw it.
        r.send(Command::NetUp { may_ask_wifi: false });
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        // The first pass's end, then a pass that doesn't ask for Wi-Fi.
        assert_eq!(
            notices,
            vec![
                Notice::WantWifi { on: false, manual: false },
                Notice::Status(StatusLine::Syncing(None)),
                Notice::Status(StatusLine::WifiOff(1)),
            ]
        );
    }

    #[test]
    fn interrupt_ends_the_wifi_wait_without_pausing() {
        let r = rig("interrupt", queued(), WIFI_WAIT, offline_hub());
        r.send(AUTO);
        wait_for(&r, StatusLine::Connecting(None));
        r.send(Command::Interrupt);
        wait_for(&r, StatusLine::Interrupted(1));
        // Not paused: the next automatic sync goes through.
        r.send(AUTO);
        let (notices, state, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert_eq!(notices[0], Notice::WantWifi { on: false, manual: false });
        assert_eq!(statuses(&notices).last(), Some(&synced()));
        assert!(state.queue.is_empty());
    }

    #[test]
    fn interrupt_during_the_request_skips_the_wait() {
        // Sent while the request is failing: the wait it leads to ends at once.
        let r = rig("interrupt-early", queued(), WIFI_WAIT, offline_hub());
        r.send(AUTO);
        r.send(Command::Interrupt);
        let (notices, state, ..) = r.finish();
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), StatusLine::Connecting(None), StatusLine::Interrupted(1)]
        );
        assert_eq!(notices.last(), Some(&Notice::WantWifi { on: false, manual: false }));
        // Recorded as a known result, so older builds still read the state file.
        assert_eq!(state.last_sync.map(|o| o.result), Some(SyncResult::Offline));
    }

    #[test]
    fn interrupt_without_a_wait_does_nothing() {
        let r = rig("interrupt-idle", ClientState::default(), WIFI_WAIT, FakeHub::default());
        r.send(Command::Interrupt);
        r.send(AUTO);
        r.send(Command::Interrupt);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 1);
        assert_eq!(statuses(&notices).last(), Some(&synced()));
        assert!(!asked_wifi(&notices));
    }

    #[test]
    fn mode_change_lifts_pause() {
        let r = paused("mode");
        r.send(Command::ModeChanged { may_ask_wifi: false });
        wait_for(&r, StatusLine::WifiOff(1));
        assert_eq!(sent(&r), 1);
        r.send(Command::ModeChanged { may_ask_wifi: true });
        wait_for(&r, synced());
        assert_eq!(sent(&r), 2);
    }

    #[test]
    fn mode_change_to_off_replaces_the_pause() {
        let r = rig("mode-empty", ClientState::default(), Duration::from_millis(20), offline_hub());
        r.send(AUTO);
        wait_for(&r, StatusLine::Paused(0));
        // Nothing queued: still no « En pause », so the menu reads « Synchroniser ».
        r.send(Command::ModeChanged { may_ask_wifi: false });
        let (notices, ..) = r.finish();
        assert_eq!(statuses(&notices).last(), Some(&StatusLine::WifiOff(0)));
    }

    #[test]
    fn mode_change_to_off_keeps_a_sync_time() {
        let r = rig("mode-synced", ClientState::default(), WIFI_WAIT, FakeHub::default());
        r.send(AUTO);
        r.send(Command::ModeChanged { may_ask_wifi: false });
        let (notices, ..) = r.finish();
        assert_eq!(statuses(&notices).last(), Some(&synced()));
    }

    #[test]
    fn unreachable_does_not_pause() {
        let hub = FakeHub::default();
        hub.replies.lock().unwrap().push_back(Err(HubError::Unreachable));
        let r = rig("unreachable-pause", queued(), WIFI_WAIT, hub);
        r.send(AUTO);
        r.send(AUTO);
        let (_, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
    }

    #[test]
    fn held_changes_are_still_recorded() {
        let r = paused("held-save");
        r.send(Command::Save("https://a.example/".into()));
        r.send(AUTO);
        wait_for(&r, StatusLine::Paused(2));
    }

    #[test]
    fn server_error_does_not_ask_wifi() {
        let hub = FakeHub::default();
        hub.replies.lock().unwrap().push_back(Err(HubError::Unreachable));
        let r = rig("server-error", queued(), WIFI_WAIT, hub);
        r.send(AUTO);
        let (notices, ..) = r.finish();
        assert!(!asked_wifi(&notices));
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), StatusLine::Unreachable]
        );
    }

    #[test]
    fn wifi_notices_carry_the_trigger() {
        let r = rig("trigger", queued(), WIFI_WAIT, offline_hub());
        r.send(MANUAL);
        r.send(NET_UP);
        let (notices, ..) = r.finish();
        assert_eq!(notices[1], Notice::WantWifi { on: true, manual: true });
        assert_eq!(notices.last(), Some(&Notice::WantWifi { on: false, manual: true }));
    }

    #[test]
    fn manual_sync_during_auto_wait_makes_the_pass_manual() {
        let r = rig("upgrade", queued(), WIFI_WAIT, offline_hub());
        r.send(AUTO);
        wait_for(&r, StatusLine::Connecting(None));
        r.send(MANUAL);
        // Ends the wait: the pass gives up as a manual one.
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 1);
        assert_eq!(
            notices,
            vec![
                Notice::WantWifi { on: false, manual: false },
                Notice::WantWifi { on: true, manual: true },
                Notice::Status(StatusLine::Offline(1)),
                Notice::WantWifi { on: false, manual: true },
            ]
        );
    }

    #[test]
    fn second_no_network_is_unreachable() {
        let r = rig("second", queued(), WIFI_WAIT, offline_hub_n(2));
        r.send(AUTO);
        r.send(NET_UP);
        let (notices, ..) = r.finish();
        assert_eq!(
            statuses(&notices),
            vec![
                StatusLine::Syncing(None),
                StatusLine::Connecting(None),
                StatusLine::Syncing(None),
                StatusLine::Unreachable
            ]
        );
        assert_eq!(notices.last(), Some(&Notice::WantWifi { on: false, manual: false }));
    }

    #[test]
    fn interrupted_download_is_refetched() {
        let hub = FakeHub::default();
        hub.cut.lock().unwrap().insert("v2".into());
        let r = rig("refetch", ClientState::default(), WIFI_WAIT, hub);
        r.send(AUTO);
        r.send(AUTO);
        let (notices, _, hub, dir) = r.finish();

        let sent = hub.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].held.is_empty());
        assert_eq!(sent[1].held, [("d1".to_string(), "v1".to_string())].into());
        // d2, being read elsewhere, gets its state once its file is in.
        let plans = plans(&notices);
        assert!(plans[0].apply_status.iter().all(|(id, _)| id != "d2"));
        assert!(plans[0].apply_position.iter().all(|(id, ..)| id != "d2"));
        assert_eq!(plans[1].apply_status, vec![("d2".into(), LocalStatus::Reading)]);
        assert_eq!(
            fs::read_to_string(dir.join("d2-v2.epub")).unwrap(),
            "epub v2"
        );
        let names: BTreeSet<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(
            names,
            ["d1-v1.epub".to_string(), "d2-v2.epub".to_string()].into()
        );
    }

    #[test]
    fn interrupted_download_leaves_no_file() {
        let hub = FakeHub::default();
        hub.cut.lock().unwrap().insert("v2".into());
        let r = rig("cut", ClientState::default(), WIFI_WAIT, hub);
        r.send(AUTO);
        let (notices, _, _, dir) = r.finish();
        assert!(dir.join("d1-v1.epub").exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no .part, no d2");
        // Failures count as done.
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), downloading(0, 2), downloading(2, 2), synced()]
        );
    }

    fn gated() -> (FakeHub, Receiver<()>, Sender<()>) {
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let hub = FakeHub {
            gate: Some((entered_tx, Mutex::new(release_rx))),
            ..FakeHub::default()
        };
        (hub, entered, release)
    }

    #[test]
    fn syncs_coalesce() {
        let (hub, entered, release) = gated();
        let r = rig(
            "coalesce",
            ClientState::default(),
            Duration::from_millis(20),
            hub,
        );
        r.send(AUTO);
        entered.recv().unwrap();
        // Coalesced into one more pass.
        for c in [AUTO, MANUAL, AUTO] {
            r.send(c);
        }
        release.send(()).unwrap();
        entered.recv().unwrap();
        drop(release);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert!(!asked_wifi(&notices));
    }

    #[test]
    fn snapshot_during_sync_is_applied_after() {
        let (hub, entered, release) = gated();
        let mut s = reading();
        s.docs.get_mut("d").unwrap().last_write_id = "w0".into();
        // Holds d's file: not downloaded again.
        s.manifest = Some(manifest(vec![doc("d", server_state(1, "reading", 0.1, 3, "w0"))]));
        let r = rig("snapshot", s, WIFI_WAIT, hub);
        fs::copy(ARTICLE, r.dir.join("d-v1.epub")).unwrap();
        r.send(Command::Snapshot(native(LocalStatus::Reading, Some(900))));
        r.send(AUTO);
        entered.recv().unwrap();
        let in_flight = r.hub.sent.lock().unwrap()[0].updates[0].id.clone();
        let reply = manifest(vec![doc(
            "d",
            server_state(1, "reading", 0.4, 4, &in_flight),
        )]);
        r.hub.replies.lock().unwrap().push_back(Ok(reply));
        r.send(Command::Snapshot(native(LocalStatus::Reading, Some(1500))));
        release.send(()).unwrap();
        drop(release);
        let (_, state, hub, _dir) = r.finish();

        let sent = hub.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].updates.len(), 1);
        assert_eq!(sent[0].updates[0].position, Some(article_at(900)));
        // Recorded after the reply: a new update on top of the adopted write.
        assert_eq!(state.queue.len(), 1);
        let u = &state.queue[0];
        assert_eq!(u.position, Some(article_at(1500)));
        assert_eq!(
            (u.base_rev, u.prev_write_id.as_str()),
            (4, in_flight.as_str())
        );
    }

    #[test]
    fn document_opened_during_sync_is_deferred() {
        let (hub, entered, release) = gated();
        let r = rig("opened", ClientState::default(), WIFI_WAIT, hub);
        r.send(AUTO);
        entered.recv().unwrap();
        *r.open.lock().unwrap() = Some("d2".into());
        release.send(()).unwrap();
        drop(release);
        let (notices, state, _, dir) = r.finish();
        assert!(!dir.join("d2-v2.epub").exists());
        let plan = &plans(&notices)[0];
        assert!(plan.apply_status.iter().all(|(id, _)| id != "d2"));
        assert!(plan.apply_position.iter().all(|(id, ..)| id != "d2"));
        assert_eq!(state.docs.get("d2").and_then(|d| d.adopted.as_ref()), None);
    }

    /// After the state file is lost, the files already in the library are kept.
    #[test]
    fn files_on_disk_are_not_downloaded_again_without_state() {
        let hub = FakeHub::default();
        let r = rig("lost-state", ClientState::default(), WIFI_WAIT, hub);
        fs::write(r.dir.join("d1-v1.epub"), "kept").unwrap();
        fs::write(r.dir.join("d2-v2.epub"), "kept").unwrap();
        r.send(AUTO);
        let (notices, _, _, dir) = r.finish();
        assert_eq!(fs::read_to_string(dir.join("d1-v1.epub")).unwrap(), "kept");
        assert_eq!(fs::read_to_string(dir.join("d2-v2.epub")).unwrap(), "kept");
        assert_eq!(statuses(&notices), vec![StatusLine::Syncing(None), synced()]);
    }

    #[test]
    fn open_document_is_not_downloaded() {
        let r = rig(
            "open",
            ClientState::default(),
            WIFI_WAIT,
            FakeHub::default(),
        );
        *r.open.lock().unwrap() = Some("d2".into());
        r.send(AUTO);
        let (_, _, _, dir) = r.finish();
        assert!(dir.join("d1-v1.epub").exists());
        assert!(!dir.join("d2-v2.epub").exists());
    }

    /// Shows the elapsed time from the start, refreshed every 10 ms.
    fn ticking() -> Timing {
        Timing {
            show_after: Duration::ZERO,
            tick: Duration::from_millis(10),
            ..Timing::default()
        }
    }

    #[test]
    fn quick_sync_shows_no_elapsed() {
        let r = rig_timing("quick", ClientState::default(), FakeHub::default(), Timing::default());
        r.send(AUTO);
        let (notices, ..) = r.finish();
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing(None), downloading(0, 2), downloading(2, 2), synced()]
        );
    }

    #[test]
    fn long_request_shows_elapsed() {
        let (hub, entered, release) = gated();
        let r = rig_timing("long", ClientState::default(), hub, ticking());
        r.send(AUTO);
        entered.recv().unwrap();
        thread::sleep(Duration::from_millis(50));
        release.send(()).unwrap();
        drop(release);
        let (notices, ..) = r.finish();
        let s = statuses(&notices);
        assert!(s.iter().any(|s| matches!(s, StatusLine::Syncing(Some(_)))), "{s:?}");
        assert_eq!(s.last(), Some(&synced()));
        let first_download = s.iter().position(|s| matches!(s, StatusLine::Downloading { .. }));
        assert!(
            s[first_download.unwrap()..]
                .iter()
                .all(|s| !matches!(s, StatusLine::Syncing(Some(_)))),
            "{s:?}"
        );
    }

    #[test]
    fn wifi_wait_shows_connecting_elapsed() {
        let timing = Timing { wifi_wait: Duration::from_millis(50), ..ticking() };
        let r = rig_timing("connecting", queued(), offline_hub(), timing);
        r.send(AUTO);
        // The sender stays alive: only the bounded wait can end the pass.
        let mut notices = vec![];
        while notices.last() != Some(&Notice::WantWifi { on: false, manual: false }) {
            let n = r.notices.recv_timeout(Duration::from_secs(5));
            notices.push(n.expect("the Wi-Fi wait is bounded"));
        }
        let s = statuses(&notices);
        let connecting = s.iter().position(|s| *s == StatusLine::Connecting(None));
        assert!(
            s[connecting.expect("Connecting(None)")..]
                .iter()
                .any(|s| matches!(s, StatusLine::Connecting(Some(_)))),
            "{s:?}"
        );
        assert_eq!(s.last(), Some(&StatusLine::Paused(1)));
    }

    #[test]
    fn dropped_ticker_stops_publishing() {
        let (tx, rx) = mpsc::channel();
        let notify = Arc::new(move |n| {
            let _ = tx.send(n);
        });
        let ticker = Ticker::start(Instant::now(), ticking(), notify);
        rx.recv_timeout(Duration::from_secs(5)).expect("ticks");
        // What a panic unwinding through `sync` does.
        drop(ticker);
        while rx.try_recv().is_ok() {}
        // The thread is joined: the sender it held is gone.
        assert_eq!(rx.recv_timeout(Duration::from_millis(50)), Err(mpsc::RecvTimeoutError::Disconnected));
    }
}
