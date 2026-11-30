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
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long a sync waits for Wi-Fi it asked for.
pub const WIFI_WAIT: Duration = Duration::from_secs(45);

/// The download progress is shown at most this often: each change repaints the status line.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// `online`: whether Wi-Fi is up when the sync is asked for.
    Sync { online: bool },
    /// Wi-Fi came up; only ends a running Wi-Fi wait.
    NetUp,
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
    /// Turn Wi-Fi on (true) or back off (false).
    WantWifi(bool),
    /// A reply was adopted: Plato applies the plan and refreshes from the manifest.
    Applied(NativePlan, Reply),
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatusLine {
    Syncing,
    /// Files fetched in this pass, failures included, out of `total`.
    Downloading { done: usize, total: usize },
    /// Local time, like "19 h 26".
    SyncedAt(String),
    /// Updates still queued.
    Offline(usize),
    Unreachable,
    Unauthorized,
    /// The sync went through but the server refused saving links to Readeck: why.
    SaveRefused(String),
}

impl fmt::Display for StatusLine {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            StatusLine::Syncing => write!(f, "Synchronisation…"),
            StatusLine::Downloading { done, total } => write!(f, "Téléchargement {done}/{total}"),
            StatusLine::SyncedAt(t) => write!(f, "Synchronisé à {t}"),
            StatusLine::Offline(n) => write!(f, "Hors ligne, {n} en attente"),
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
    notices: impl Fn(Notice) + Send + 'static,
) -> Sender<Command> {
    let store = JsonFileStore {
        path: settings.library_path.join(STATE_FILE),
    };
    let dir = settings.library_path.clone();
    let hub = move || HttpHub::new(&settings.url, &settings.token);
    spawn_with(hub, store, dir, open, WIFI_WAIT, PROGRESS_EVERY, notices)
}

/// `hub` is built on the worker thread.
pub(crate) fn spawn_with<H: Hub>(
    hub: impl FnOnce() -> H + Send + 'static,
    store: impl StateStore + Send + 'static,
    dir: PathBuf,
    open: Open,
    wifi_wait: Duration,
    progress_every: Duration,
    notices: impl Fn(Notice) + Send + 'static,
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
            wifi_wait,
            progress_every,
            notify: notices,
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
    wifi_wait: Duration,
    progress_every: Duration,
    notify: F,
    rx: Receiver<Command>,
}

impl<H: Hub, S: StateStore, F: Fn(Notice)> Worker<H, S, F> {
    /// Commands are read only between passes and during the Wi-Fi wait: those sent while a
    /// batch is in flight wait in the channel, so `record_local` never runs between
    /// taking a batch and the adoption of its reply.
    fn run(&mut self) {
        while let Ok(cmd) = self.rx.recv() {
            let mut next = self.handle(cmd);
            while let Some(online) = next {
                self.sync(online);
                // Syncs received meanwhile coalesce into one more pass, with the latest online.
                next = None;
                while let Ok(cmd) = self.rx.try_recv() {
                    next = self.handle(cmd).or(next);
                }
            }
        }
    }

    /// Applies a command; `Some(online)` if it asks for a sync.
    fn handle(&mut self, cmd: Command) -> Option<bool> {
        match cmd {
            Command::Sync { online } => return Some(online),
            Command::NetUp => {}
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

    fn sync(&mut self, online: bool) {
        (self.notify)(Notice::Status(StatusLine::Syncing));
        let asked = !online;
        if asked {
            (self.notify)(Notice::WantWifi(true));
            if !self.wait_for_wifi() {
                self.finish(
                    SyncResult::Offline,
                    StatusLine::Offline(self.state.queue.len() + self.state.pending_links.len()),
                );
                (self.notify)(Notice::WantWifi(false));
                return;
            }
        }
        self.post();
        if asked {
            (self.notify)(Notice::WantWifi(false));
        }
    }

    /// Waits for `NetUp`, handling the other commands; a pass has not started yet.
    fn wait_for_wifi(&mut self) -> bool {
        let deadline = Instant::now() + self.wifi_wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Command::NetUp) => return true,
                // This very pass will carry everything queued so far.
                Ok(Command::Sync { .. }) => {}
                Ok(cmd) => {
                    self.handle(cmd);
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    fn post(&mut self) {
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
            Err(HubError::Unauthorized) => {
                return self.finish(SyncResult::Unauthorized, StatusLine::Unauthorized);
            }
            Err(HubError::Unreachable | HubError::Incomplete) => {
                return self.finish(SyncResult::Unreachable, StatusLine::Unreachable);
            }
        };
        let sent: Vec<String> = batch.updates.into_iter().map(|u| u.id).collect();
        let refused = ack_saves(&mut self.state, &std::mem::take(&mut reply.saves));
        // A failed download is fetched next time; until then its document is not adopted.
        self.download_all(&downloads(&reply, &held, self.open().as_deref()));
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
    }

    /// Downloads `todo`, showing the progress at start, at the end, and at most every
    /// `progress_every` in between.
    fn download_all(&self, todo: &[(String, String)]) {
        if todo.is_empty() {
            return;
        }
        let total = todo.len();
        let show = |done| (self.notify)(Notice::Status(StatusLine::Downloading { done, total }));
        show(0);
        let mut shown = Instant::now();
        for (i, (id, version)) in todo.iter().enumerate() {
            self.download(id, version);
            if i + 1 < total && shown.elapsed() >= self.progress_every {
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

    /// Records the outcome (read by tools/e2e) and shows it.
    fn finish(&mut self, result: SyncResult, status: StatusLine) {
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
        rig_every(name, state, wait, hub, PROGRESS_EVERY)
    }

    /// `every`: the download progress interval.
    fn rig_every(name: &str, state: ClientState, wait: Duration, hub: FakeHub, every: Duration) -> Rig {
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
            wait,
            every,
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

    const ONLINE: Command = Command::Sync { online: true };
    const OFFLINE: Command = Command::Sync { online: false };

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
        r.send(ONLINE);
        let (notices, ..) = r.finish();
        assert_eq!(
            statuses(&notices),
            vec![
                StatusLine::Syncing,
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
        r.send(ONLINE);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap()[0].held.len(), 2);
        assert_eq!(statuses(&notices), vec![StatusLine::Syncing, synced()]);
    }

    /// A client holding doc "d" with one finished-reading update queued.
    fn queued() -> ClientState {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        s
    }

    #[test]
    fn status_line_is_french() {
        assert_eq!(StatusLine::Syncing.to_string(), "Synchronisation…");
        assert_eq!(
            StatusLine::SyncedAt("19 h 26".into()).to_string(),
            "Synchronisé à 19 h 26"
        );
        assert_eq!(
            StatusLine::Offline(3).to_string(),
            "Hors ligne, 3 en attente"
        );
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
    fn worker_posts_queue_and_applies_reply() {
        let r = rig("posts", reading(), WIFI_WAIT, FakeHub::default());
        r.send(Command::Snapshot(native(LocalStatus::Finished, None)));
        r.send(ONLINE);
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
            vec![StatusLine::Syncing, downloading(0, 2), downloading(2, 2), synced()]
        );
        assert!(!notices.iter().any(|n| matches!(n, Notice::WantWifi(_))));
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
            r.send(ONLINE);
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
        let r = rig("offline-saves", s, Duration::ZERO, FakeHub::default());
        r.send(OFFLINE);
        let (notices, ..) = r.finish();
        assert!(statuses(&notices).contains(&StatusLine::Offline(2)));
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
        r.send(ONLINE);
        let (notices, state, _, _dir) = r.finish();
        assert_eq!(state.queue, before.queue);
        assert_eq!(state.docs, before.docs);
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing, StatusLine::Unreachable]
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
        r.send(ONLINE);
        let (notices, state, _, _dir) = r.finish();
        assert_eq!(state.queue, before.queue);
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing, StatusLine::Unauthorized]
        );
    }

    #[test]
    fn worker_gives_up_without_network() {
        let r = rig(
            "offline",
            queued(),
            Duration::from_millis(20),
            FakeHub::default(),
        );
        // Ignored: no wait is running.
        r.send(Command::NetUp);
        r.send(OFFLINE);
        // The sender stays alive: only the bounded wait can end the pass.
        let mut notices = vec![];
        while notices.last() != Some(&Notice::WantWifi(false)) {
            let n = r.notices.recv_timeout(Duration::from_secs(5));
            notices.push(n.expect("the Wi-Fi wait is bounded"));
        }
        assert_eq!(
            notices,
            vec![
                Notice::Status(StatusLine::Syncing),
                Notice::WantWifi(true),
                Notice::Status(StatusLine::Offline(1)),
                Notice::WantWifi(false),
            ]
        );
        let (rest, state, hub, _dir) = r.finish();
        assert!(rest.is_empty());
        assert!(hub.sent.lock().unwrap().is_empty());
        assert_eq!(state.queue.len(), 1);
    }

    #[test]
    fn worker_waits_for_netup() {
        let r = rig("netup", queued(), WIFI_WAIT, FakeHub::default());
        r.send(OFFLINE);
        r.send(Command::NetUp);
        let (notices, state, _, _dir) = r.finish();
        assert_eq!(notices[1], Notice::WantWifi(true));
        assert_eq!(notices.last(), Some(&Notice::WantWifi(false)));
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing, downloading(0, 2), downloading(2, 2), synced()]
        );
        assert!(state.queue.is_empty());
    }

    #[test]
    fn interrupted_download_is_refetched() {
        let hub = FakeHub::default();
        hub.cut.lock().unwrap().insert("v2".into());
        let r = rig("refetch", ClientState::default(), WIFI_WAIT, hub);
        r.send(ONLINE);
        r.send(ONLINE);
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
        r.send(ONLINE);
        let (notices, _, _, dir) = r.finish();
        assert!(dir.join("d1-v1.epub").exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no .part, no d2");
        // Failures count as done.
        assert_eq!(
            statuses(&notices),
            vec![StatusLine::Syncing, downloading(0, 2), downloading(2, 2), synced()]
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
        r.send(ONLINE);
        entered.recv().unwrap();
        // The latest online wins: one more pass, without asking for Wi-Fi.
        for c in [OFFLINE, OFFLINE, ONLINE] {
            r.send(c);
        }
        release.send(()).unwrap();
        entered.recv().unwrap();
        drop(release);
        let (notices, _, hub, _dir) = r.finish();
        assert_eq!(hub.sent.lock().unwrap().len(), 2);
        assert!(!notices.iter().any(|n| matches!(n, Notice::WantWifi(_))));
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
        r.send(ONLINE);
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
        r.send(ONLINE);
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

    #[test]
    fn open_document_is_not_downloaded() {
        let r = rig(
            "open",
            ClientState::default(),
            WIFI_WAIT,
            FakeHub::default(),
        );
        *r.open.lock().unwrap() = Some("d2".into());
        r.send(ONLINE);
        let (_, _, _, dir) = r.finish();
        assert!(dir.join("d1-v1.epub").exists());
        assert!(!dir.join("d2-v2.epub").exists());
    }
}
