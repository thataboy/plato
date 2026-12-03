//! The sync client against reader-hub's local stack (real Readeck and reader-hub, `dev/stack` in
//! the reader-hub repository). Run by hand, one test at a time (`--test-threads=1`: the tests
//! share the stack's single device token and its Readeck):
//!
//! ```sh
//! $READER_HUB_DIR/dev/stack/up.sh
//! cargo test -p plato-core --test reader_hub_integration -- --ignored --test-threads=1
//! $READER_HUB_DIR/dev/stack/down.sh
//! ```
//!
//! `READER_HUB_DIR` defaults to `~/Projects/github.com/Crocmagnon/reader-hub`. Without the stack's
//! `env` file the tests skip. Each test uses its own device directory and its own bookmarks, and
//! archives them when it passes, so the library is back to the stack's three articles. A failed
//! test may leave its bookmark in the library: restart the stack (`down.sh`, then `up.sh`) for a
//! clean one.

use plato_core::document::epub::EpubDocument;
use plato_core::reader_hub::adapters::epub::{to_native, to_protocol};
use plato_core::reader_hub::domain::types::{
    LocalStatus, NativeDoc, NativePlan as Plan, Position, Reply,
};
use plato_core::reader_hub::domain::file_name;
use plato_core::reader_hub::worker::{spawn, Command, Notice, StatusLine};
use plato_core::settings::ReaderHubSettings;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// How long a change may take to cross the stack: reader-hub polls Readeck every 2 seconds.
const BOUND: Duration = Duration::from_secs(30);

/// The titles of the articles the stack bookmarks at startup (`dev/stack/articles`).
const SEEDED: [&str; 3] = [
    "Notes from an Abandoned Orchard",
    "The Clockmaker's Apprentice",
    "The Keeper of the Northern Light",
];

struct Stack {
    dir: PathBuf,
    env: HashMap<String, String>,
}

/// The running stack, or None (with a message) when it is not up.
fn stack() -> Option<Stack> {
    let dir = std::env::var_os("READER_HUB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap())
                .join("Projects/github.com/Crocmagnon/reader-hub")
        });
    let path = dir.join("dev/stack/run/env");
    let Ok(text) = fs::read_to_string(&path) else {
        eprintln!(
            "skipped: no {} (start reader-hub's dev/stack/up.sh)",
            path.display()
        );
        return None;
    };
    let env = text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Some(Stack { dir, env })
}

impl Stack {
    /// Runs `stack.py readeck <args>` and returns its output.
    fn readeck(&self, args: &[&str]) -> String {
        let out = process::Command::new("python3")
            .arg(self.dir.join("dev/stack/stack.py"))
            .arg("readeck")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "stack.py readeck {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A new bookmark of one of the stack's articles, loaded by Readeck; its ID.
    fn add_bookmark(&self, article: &str) -> String {
        let url = format!(
            "{}/{}?copy={}",
            self.env["ARTICLES_URL"],
            article,
            uuid::Uuid::new_v4()
        );
        self.readeck(&["add", &url])
    }

    fn bookmark(&self, id: &str) -> Value {
        serde_json::from_str(&self.readeck(&["get", id])).unwrap()
    }

    /// Waits until the bookmark satisfies `ok`.
    fn wait_bookmark(&self, id: &str, what: &str, ok: impl Fn(&Value) -> bool) {
        let deadline = Instant::now() + BOUND;
        loop {
            let b = self.bookmark(id);
            if ok(&b) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Readeck never showed {what}: {b}"
            );
            thread::sleep(Duration::from_millis(500));
        }
    }
}

/// A Kobo running the real sync worker (HttpHub, JsonFileStore) in its own directory.
struct Device {
    dir: PathBuf,
    tx: Sender<Command>,
    rx: Receiver<Notice>,
}

impl Device {
    fn new(stack: &Stack, name: &str) -> Device {
        let dir = std::env::temp_dir().join(format!("reader-hub-it-{name}-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        let settings = ReaderHubSettings {
            url: stack.env["READER_HUB_URL"].clone(),
            token: stack.env["READER_HUB_TOKEN"].clone(),
            library_path: dir.clone(),
        };
        let (notices, rx) = mpsc::channel();
        // Updates go beside it: never next to the real installation.
        let tx = spawn(settings, dir.join("reader-kobo"), Default::default(), move |n| {
            let _ = notices.send(n);
        });
        Device { dir, tx, rx }
    }

    fn sync(&self) -> (Plan, Reply) {
        self.tx.send(Command::Sync { manual: true, may_ask_wifi: true }).unwrap();
        loop {
            match self
                .rx
                .recv_timeout(BOUND)
                .expect("no answer from the worker")
            {
                Notice::Applied(plan, reply) => return (plan, reply),
                Notice::Status(
                    s @ (StatusLine::Unreachable
                    | StatusLine::Unauthorized
                    | StatusLine::Offline(_)
                    | StatusLine::Paused(_)
                    | StatusLine::WifiOff(_)),
                ) => {
                    panic!("sync failed: {s}")
                }
                _ => {}
            }
        }
    }

    /// Syncs until `ok`, within the bound.
    fn sync_until(&self, what: &str, ok: impl Fn(&Plan, &Reply) -> bool) -> (Plan, Reply) {
        let deadline = Instant::now() + BOUND;
        loop {
            let (plan, reply) = self.sync();
            if ok(&plan, &reply) {
                return (plan, reply);
            }
            assert!(Instant::now() < deadline, "no sync showed {what}: {plan:?}");
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn epub(&self, id: &str, version: &str) -> EpubDocument {
        EpubDocument::new(self.dir.join(file_name(id, version))).unwrap()
    }

    /// Records Plato's state of the file `version`, at `position` if any.
    fn record(&self, id: &str, version: &str, status: LocalStatus, position: Option<Position>) {
        let offset = position.map(|p| to_native(&mut self.epub(id, version), &p).unwrap());
        let doc = NativeDoc {
            id: id.to_string(),
            version: version.to_string(),
            status,
            offset,
        };
        self.tx.send(Command::Snapshot(vec![doc])).unwrap();
    }

    /// Adds a bookmark and syncs until it reaches the device: (bookmark ID, document ID, file).
    fn add(&self, stack: &Stack, article: &str) -> (String, String, String) {
        let (_, before) = self.sync();
        let known: BTreeSet<String> = before.documents.iter().map(|d| d.id.clone()).collect();
        let bookmark = stack.add_bookmark(article);
        let (_, reply) =
            self.sync_until("the new bookmark", |_, r| r.documents.len() > known.len());
        let doc = reply
            .documents
            .iter()
            .find(|d| !known.contains(&d.id))
            .unwrap();
        (bookmark, doc.id.clone(), doc.file.clone())
    }

    /// Archives the bookmark in Readeck and syncs until the document leaves the library.
    fn retire(&self, stack: &Stack, bookmark: &str, id: &str) {
        stack.readeck(&["archive", bookmark]);
        self.sync_until("the document gone", |_, r| {
            r.documents.iter().all(|d| d.id != id)
        });
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
#[ignore]
fn first_sync_downloads_the_library() {
    let Some(stack) = stack() else { return };
    let device = Device::new(&stack, "first");
    let (_, reply) = device.sync();
    // A failed earlier test may have left its bookmark: check the seeded articles, not a count.
    let titles: Vec<&str> = reply.documents.iter().map(|d| d.title.as_str()).collect();
    for seeded in SEEDED {
        assert!(titles.contains(&seeded), "{seeded} missing from {titles:?}");
    }
    for d in &reply.documents {
        let size = fs::metadata(device.dir.join(file_name(&d.id, &d.file)))
            .unwrap()
            .len();
        assert_eq!(size, d.file_size, "{}", d.title);
    }
}

#[test]
#[ignore]
fn finishing_archives_in_readeck() {
    let Some(stack) = stack() else { return };
    let device = Device::new(&stack, "finish");
    let (bookmark, id, file) = device.add(&stack, "lighthouse.html");
    device.record(&id, &file, LocalStatus::Finished, None);
    device.sync();
    stack.wait_bookmark(&bookmark, "the bookmark archived", |b| {
        b["is_archived"] == true
    });
    device.sync_until("the document gone", |_, r| {
        r.documents.iter().all(|d| d.id != id)
    });
}

#[test]
#[ignore]
fn readeck_progress_reaches_the_device() {
    let Some(stack) = stack() else { return };
    let device = Device::new(&stack, "progress");
    let (bookmark, id, file) = device.add(&stack, "orchard.html");
    stack.readeck(&["progress", &bookmark, "60"]);
    let (plan, _) = device.sync_until("the new position", |p, _| {
        p.apply_position.iter().any(|(d, ..)| *d == id)
    });
    let &(_, offset, _) = plan.apply_position.iter().find(|(d, ..)| *d == id).unwrap();
    let pos = to_protocol(&mut device.epub(&id, &file), &file, offset).unwrap();
    assert!((pos.fraction - 0.6).abs() < 0.01, "{pos:?}");
    device.retire(&stack, &bookmark, &id);
}

#[test]
#[ignore]
fn archived_in_readeck_is_deleted() {
    let Some(stack) = stack() else { return };
    let device = Device::new(&stack, "archive");
    let (bookmark, id, _) = device.add(&stack, "clockmaker.html");
    stack.readeck(&["archive", &bookmark]);
    // Plato deletes what the reply no longer lists.
    device.sync_until("the document unlisted", |_, r| {
        r.documents.iter().all(|d| d.id != id)
    });
}

#[test]
#[ignore]
fn position_reaches_readeck() {
    let Some(stack) = stack() else { return };
    let device = Device::new(&stack, "position");
    let (bookmark, id, file) = device.add(&stack, "lighthouse.html");
    let half = Position {
        format: 1,
        file: file.clone(),
        spine: 0,
        fraction: 0.5,
        approximate: true,
    };
    device.record(&id, &file, LocalStatus::Reading, Some(half));
    device.sync();
    stack.wait_bookmark(&bookmark, "read_progress 50", |b| b["read_progress"] == 50);
    device.retire(&stack, &bookmark, &id);
}
