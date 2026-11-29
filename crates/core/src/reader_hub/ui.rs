//! The UI thread's side of the sync: what Plato's main loop and home view call.

use super::adapters::plato;
use super::adapters::store::{JsonFileStore, STATE_FILE};
use super::domain::ports::StateStore;
use super::domain::types::{LocalStatus, Reply};
use super::worker::{self, Command, Notice, StatusLine};
use crate::context::Context;
use crate::library::Library;
use crate::metadata::SortMethod;
use crate::settings::{LibraryMode, LibrarySettings, Settings};
use crate::view::Event;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

pub struct Session {
    tx: Sender<Command>,
    library_path: PathBuf,
    /// The emulator: no Wi-Fi to manage.
    always_online: bool,
    status: Option<StatusLine>,
    manifest: Option<Reply>,
    open: Option<String>,
    /// Server statuses of the open document, set once it is closed.
    deferred_status: Vec<(String, LocalStatus)>,
    positions: RefCell<plato::Positions>,
    /// Wi-Fi was turned on for a sync: turn it back off after.
    wifi_ours: bool,
}

/// With `[reader-hub]`, declares its library, never saved to `Settings.toml`. Called right
/// after loading the settings, so that a saved selection of that library stays valid.
pub fn declare_library(settings: &mut Settings) {
    let Some(rh) = &settings.reader_hub else { return };
    if !settings.libraries.iter().any(|l| l.path == rh.library_path) {
        settings.libraries.push(LibrarySettings {
            name: "Reader hub".to_string(),
            path: rh.library_path.clone(),
            mode: LibraryMode::Database,
            sort_method: SortMethod::Rank,
            transient: true,
            ..Default::default()
        });
    }
}

/// Without `[reader-hub]`, does nothing. Otherwise starts the worker, and syncs if its library
/// is selected.
pub fn start(context: &mut Context, hub: &Sender<Event>, always_online: bool) {
    let Some(rh) = context.settings.reader_hub.clone() else { return };
    declare_library(&mut context.settings);
    if let Err(e) = fs::create_dir_all(&rh.library_path) {
        eprintln!("reader-hub: can't create {}: {}", rh.library_path.display(), e);
    }
    // The last manifest, to show the libraries before (or without) a sync.
    let manifest = JsonFileStore { path: rh.library_path.join(STATE_FILE) }.load().manifest;
    let hub = hub.clone();
    let library_path = rh.library_path.clone();
    let tx = worker::spawn(rh, move |n| {
        hub.send(Event::ReaderHub(n)).ok();
    });
    context.reader_hub = Some(Session {
        tx,
        library_path,
        always_online,
        status: None,
        manifest,
        open: None,
        deferred_status: Vec::new(),
        positions: RefCell::default(),
        wifi_ours: false,
    });
    library_loaded(context);
}

/// The session, if the selected library is the reader-hub one.
fn active(context: &Context) -> Option<&Session> {
    context.reader_hub.as_ref().filter(|s| s.library_path == context.library.home)
}

pub fn is_active(context: &Context) -> bool {
    active(context).is_some()
}

/// The selected library just changed: if it is the reader-hub one, show its libraries and sync.
pub fn library_loaded(context: &mut Context) {
    let Some(s) = active(context) else { return };
    let dirs = s.manifest.as_ref().map(plato::virtual_dirs);
    context.library.set_virtual_dirs(dirs);
    sync(context);
}

/// Records the local reading states, then syncs.
pub fn sync(context: &Context) {
    let Some(s) = active(context) else { return };
    snapshot(s, &context.library);
    let online = s.always_online || context.online;
    s.tx.send(Command::Sync { online }).ok();
}

fn snapshot(s: &Session, library: &Library) {
    if let Some(m) = &s.manifest {
        let docs = plato::local_docs(library, m, s.open.as_deref(), &mut s.positions.borrow_mut());
        s.tx.send(Command::Snapshot(docs)).ok();
    }
}

/// A reader opened the document at `path` (relative to the library).
pub fn opened(context: &mut Context, path: &Path) {
    let id = active(context).and_then(|_| plato::document_id(&context.library, path));
    if let (Some(s), Some(id)) = (context.reader_hub.as_mut(), id) {
        s.open = Some(id.clone());
        s.tx.send(Command::SetOpen(Some(id))).ok();
    }
}

/// A reader closed, after saving its reading state to the library.
pub fn reader_closed(context: &mut Context) {
    let active = is_active(context);
    let Some(s) = context.reader_hub.as_mut() else { return };
    if s.open.take().is_some() {
        s.tx.send(Command::SetOpen(None)).ok();
    }
    let deferred = std::mem::take(&mut s.deferred_status);
    if let (true, Some(m)) = (active, &s.manifest) {
        for (id, status) in deferred {
            plato::set_status(&mut context.library, m, &id, status);
        }
    }
    sync(context);
}

/// The device is about to sleep: record the open document's state, without syncing.
pub fn suspending(context: &Context) {
    if let Some(s) = active(context).filter(|s| s.open.is_some()) {
        snapshot(s, &context.library);
    }
}

pub fn net_up(context: &Context) {
    if let Some(s) = &context.reader_hub {
        s.tx.send(Command::NetUp).ok();
    }
}

/// The Wi-Fi state to set for a `WantWifi`, if any: only Wi-Fi turned on for a sync is turned off.
pub fn want_wifi(context: &mut Context, enable: bool) -> Option<bool> {
    let wifi = context.settings.wifi;
    let s = context.reader_hub.as_mut()?;
    match enable {
        true if wifi => None,
        true => {
            s.wifi_ours = true;
            Some(true)
        }
        false => std::mem::take(&mut s.wifi_ours).then_some(false),
    }
}

/// Handles a worker notice in the home view; true if the selected library changed.
pub fn on_notice(context: &mut Context, notice: &Notice) -> bool {
    let active = is_active(context);
    let Some(s) = context.reader_hub.as_mut() else { return false };
    match notice {
        Notice::Status(line) => s.status = Some(line.clone()),
        Notice::WantWifi(_) => {}
        Notice::Applied(plan, manifest) => {
            s.manifest = Some(manifest.clone());
            let open = s.open.as_deref();
            let positions = s.positions.get_mut();
            if active {
                s.deferred_status = plato::apply(&mut context.library, plan, manifest, open, positions);
                return true;
            }
            match Library::new(&s.library_path, LibraryMode::Database) {
                Ok(mut library) => {
                    s.deferred_status = plato::apply(&mut library, plan, manifest, open, positions);
                    library.flush();
                }
                Err(e) => eprintln!("reader-hub: can't load the library: {:#}", e),
            }
        }
    }
    false
}

/// The status line, shown instead of the library label when the reader-hub library is selected.
pub fn status_text(context: &Context) -> Option<String> {
    active(context)?.status.as_ref().map(ToString::to_string)
}
