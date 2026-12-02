//! The UI thread's side of the sync: what Plato's main loop and home view call.

use crate::wifi::{Action, Lease, Radio, Use, WifiManager};
use super::adapters::plato;
use super::adapters::store::{JsonFileStore, STATE_FILE};
use super::domain::ports::StateStore;
use super::domain::types::Reply;
use super::worker::{self, Command, Notice, StatusLine};
use crate::context::Context;
use crate::library::Library;
use crate::metadata::{SimpleStatus, SortMethod};
use crate::settings::{LibraryMode, LibrarySettings, Settings};
use crate::view::Event;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Instant;

pub struct Session {
    tx: Sender<Command>,
    library_path: PathBuf,
    status: Option<StatusLine>,
    manifest: Option<Reply>,
    open: worker::Open,
    /// The network use of the sync waiting for Wi-Fi.
    wifi: Lease,
}

/// With `[reader-hub]`, declares its library, never saved to `Settings.toml`. Called by Plato
/// and the emulator right after loading the settings, so that a saved selection of that
/// library stays valid.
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
pub fn start(context: &mut Context, hub: &Sender<Event>) {
    let Some(rh) = context.settings.reader_hub.clone() else { return };
    if let Err(e) = fs::create_dir_all(&rh.library_path) {
        eprintln!("reader-hub: can't create {}: {}", rh.library_path.display(), e);
    }
    // The last manifest, to show the libraries before (or without) a sync.
    let manifest = JsonFileStore { path: rh.library_path.join(STATE_FILE) }.load().manifest;
    let hub = hub.clone();
    let library_path = rh.library_path.clone();
    let open = worker::Open::default();
    let tx = worker::spawn(rh, open.clone(), move |n| {
        hub.send(Event::ReaderHub(n)).ok();
    });
    context.reader_hub = Some(Session {
        tx,
        library_path,
        status: None,
        manifest,
        open,
        wifi: Lease::default(),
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
    sync(context, false);
}

/// Records the local reading states, then syncs. `manual`: asked by the reader from the menu.
pub fn sync(context: &Context, manual: bool) {
    let Some(s) = active(context) else { return };
    snapshot(s, &context.library);
    // The automatic right, even for a manual sync: it decides whether a failure pauses.
    let may_ask_wifi = context.wifi.may_switch_on(Use::Automatic);
    s.tx.send(Command::Sync { manual, may_ask_wifi }).ok();
}

/// The Wi-Fi mode changed: lifts the pause, and syncs if the new mode allows it.
pub fn mode_changed(context: &Context) {
    if let Some(s) = &context.reader_hub {
        let may_ask_wifi = context.wifi.may_switch_on(Use::Automatic);
        s.tx.send(Command::ModeChanged { may_ask_wifi }).ok();
    }
}

/// The status line menu's sync entry: it also lifts the pause.
pub fn sync_label(context: &Context) -> &'static str {
    match active(context).and_then(|s| s.status.as_ref()) {
        Some(StatusLine::Paused(_)) => "Synchroniser et reprendre",
        _ => "Synchroniser",
    }
}

/// « Ajouter à Readeck »: the worker queues the link, sent with the next sync (started now if
/// the reader-hub library is selected).
pub fn save_link(context: &Context, url: &str) {
    let Some(s) = &context.reader_hub else { return };
    s.tx.send(Command::Save(url.to_string())).ok();
    sync(context, false);
}

fn snapshot(s: &Session, library: &Library) {
    if let Some(m) = &s.manifest {
        s.tx.send(Command::Snapshot(plato::local_docs(library, m))).ok();
    }
}

/// A reader opened the document at `path` (relative to the library).
pub fn opened(context: &mut Context, path: &Path) {
    let id = active(context).and_then(|_| plato::document_id(&context.library, path));
    if let (Some(s), Some(id)) = (&context.reader_hub, id) {
        *s.open.lock().unwrap() = Some(id);
    }
}

/// A reader closed, after saving its reading state to the library.
pub fn reader_closed(context: &mut Context) {
    if let Some(s) = &context.reader_hub {
        s.open.lock().unwrap().take();
    }
    sync(context, false);
}

/// Before "Mark As": a reader-hub document leaving Finished restarts from the beginning.
pub fn setting_status(context: &mut Context, path: &Path, status: SimpleStatus) {
    if status != SimpleStatus::Finished && is_active(context) {
        plato::rewind_if_finished(&mut context.library, path);
    }
}

/// The device is about to sleep: interrupt a Wi-Fi wait, and record the open document's state,
/// without syncing.
pub fn suspending(context: &Context) {
    if let Some(s) = &context.reader_hub {
        s.tx.send(Command::Interrupt).ok();
    }
    if let Some(s) = active(context).filter(|s| s.open.lock().unwrap().is_some()) {
        snapshot(s, &context.library);
    }
}

pub fn net_up(context: &Context) {
    if let Some(s) = &context.reader_hub {
        s.tx.send(Command::NetUp { may_ask_wifi: context.wifi.may_switch_on(Use::Automatic) }).ok();
    }
}

/// Starts (`on`) or ends the sync's use of the network for a `WantWifi`; the action to apply.
pub fn want_wifi(context: &mut Context, on: bool, manual: bool) -> Option<Action> {
    let s = context.reader_hub.as_mut()?;
    s.want_wifi(&mut context.wifi, on, manual, Instant::now())
}

impl Session {
    /// The worker asks for Wi-Fi only when it may; a use denied while the device goes to sleep
    /// is only logged. A radio already connected won't report `NetUp` again: the worker gets
    /// it at once and retries.
    fn want_wifi(&mut self, wifi: &mut WifiManager, on: bool, manual: bool, now: Instant) -> Option<Action> {
        if !on {
            self.wifi.release(wifi, now);
            return None;
        }
        let use_ = if manual { Use::Explicit } else { Use::Automatic };
        let action = self.wifi.take(wifi, use_, now)
                         .map_err(|_| eprintln!("reader-hub: Wi-Fi denied to the sync"))
                         .ok()
                         .flatten();
        if matches!(wifi.radio(), Radio::Connected(_)) {
            self.tx.send(Command::NetUp { may_ask_wifi: wifi.may_switch_on(Use::Automatic) }).ok();
        }
        action
    }
}

/// Handles a worker notice in the home view; true if the selected library changed.
pub fn on_notice(context: &mut Context, notice: &Notice) -> bool {
    let active = is_active(context);
    let Some(s) = context.reader_hub.as_mut() else { return false };
    match notice {
        Notice::Status(line) => s.status = Some(line.clone()),
        Notice::WantWifi { .. } => {}
        Notice::Applied(plan, manifest) => {
            s.manifest = Some(manifest.clone());
            let open = s.open.lock().unwrap().clone();
            let open = open.as_deref();
            if active {
                plato::apply(&mut context.library, plan, manifest, open);
                context.library.flush();
                return true;
            }
            match Library::new(&s.library_path, LibraryMode::Database) {
                Ok(mut library) => {
                    plato::apply(&mut library, plan, manifest, open);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::WifiMode;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn wifi_asked_on_a_connected_radio_is_up_at_once() {
        let (tx, rx) = mpsc::channel();
        let mut s = Session {
            tx,
            library_path: PathBuf::new(),
            status: None,
            manifest: None,
            open: worker::Open::default(),
            wifi: Lease::default(),
        };
        let now = Instant::now();
        let (mut wifi, _) = WifiManager::new(WifiMode::OnDemand, Duration::from_secs(180), Radio::On, now);
        assert_eq!(s.want_wifi(&mut wifi, true, true, now), Some(Action::Scan));
        assert!(rx.try_recv().is_err());
        s.want_wifi(&mut wifi, false, true, now);
        wifi.observe(Radio::Connected(None), now);
        assert_eq!(s.want_wifi(&mut wifi, true, false, now), None);
        assert_eq!(rx.try_recv(), Ok(Command::NetUp { may_ask_wifi: true }));
    }
}
