//! Shared EPUB layout settings and bounded chapter lookahead for readers
//! with whole-book pagination disabled.
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use crate::document::{Document, Location, TocEntry, epub::EpubDocument};
use crate::metadata::TextAlign;
use crate::settings::DEFAULT_FONT_FAMILY;
use crate::view::{Event, Hub, Id};

#[derive(Clone, PartialEq)]
pub(super) struct Layout {
    pub path: PathBuf,
    pub cache_root: PathBuf,
    pub dims: (u32, u32),
    pub dpi: u16,
    pub font_size: f32,
    pub font_family: String,
    pub font_path: String,
    pub margin_width: i32,
    pub margin_applied: bool,
    pub progress_bar: bool,
    pub line_height: f32,
    pub text_align: TextAlign,
    pub hyphen_penalty: i32,
    pub stretch_tolerance: f32,
    pub ignore_document_css: bool,
    pub extra_css: String,
}

impl Layout {
    pub(super) fn open(&self) -> Option<EpubDocument> {
        self.try_open().map_err(|error| eprintln!("{}: {error:#}", self.path.display())).ok()
    }

    pub(super) fn try_open(&self) -> anyhow::Result<EpubDocument> {
        let mut doc = EpubDocument::new(&self.path)?;
        doc.set_layout_cache_root(&self.cache_root);
        doc.layout(self.dims.0, self.dims.1, self.font_size, self.dpi);
        // Match Reader::new, including its default-margin behavior.
        if self.margin_applied {
            doc.set_margin_width(self.margin_width, self.progress_bar);
        }
        if self.font_family != DEFAULT_FONT_FAMILY {
            doc.set_font_family(&self.font_family, &self.font_path);
        }
        doc.set_line_height(self.line_height);
        doc.set_text_align(self.text_align);
        doc.set_hyphen_penalty(self.hyphen_penalty);
        doc.set_stretch_tolerance(self.stretch_tolerance);
        doc.set_ignore_document_css(self.ignore_document_css);
        doc.set_extra_css(&self.extra_css);
        Ok(doc)
    }
}

pub(super) struct Request {
    pub generation: Id,
    pub page: usize,
    pub layout: Layout,
    pub toc: Vec<TocEntry>,
    pub extra_files: usize,
}

pub(super) struct Worker {
    sender: mpsc::Sender<Job>,
    latest: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    active_cancel: Mutex<Option<Arc<AtomicBool>>>,
}

struct Job {
    request: Request,
    cancel: Arc<AtomicBool>,
}

impl Worker {
    pub fn new(reader: Id, hub: Hub) -> Self {
        let mut layout = None;
        let mut document = None;
        Self::spawn(reader, hub, move |request, current, cancel| {
            if layout.as_ref() != Some(&request.layout) {
                document = request.layout.open();
                layout = Some(request.layout.clone());
            }
            let result = document.as_mut().and_then(|doc| {
                doc.set_layout_cancel_token(Some(cancel.clone()));
                if !current() { return None; }
                doc.resolve_location(Location::Exact(request.page))?;
                if !current() { return None; }
                doc.chapter_turns(request.page, &request.toc, request.extra_files)
            });
            // Even a cancelled count can have completed spines. Publish those
            // and release their reservations before waiting for another request.
            if let Some(doc) = &mut document { doc.flush_layout_cache(); }
            // Release the temporary lookahead display lists on the Voyage.
            if cfg!(all(target_arch = "arm", target_env = "musl")) {
                document = None;
                layout = None;
            }
            result
        })
    }

    fn spawn<F>(reader: Id, hub: Hub, mut count: F) -> Self
    where F: FnMut(&Request, &dyn Fn() -> bool, &Arc<AtomicBool>) -> Option<usize> + Send + 'static {
        let (sender, receiver) = mpsc::channel::<Job>();
        let latest = Arc::new(AtomicU64::new(0));
        let running = Arc::new(AtomicBool::new(true));
        let worker_latest = latest.clone();
        let worker_running = running.clone();
        thread::spawn(move || {
            // On Kobo, keep foreground navigation responsive even during an
            // uninterruptible parser or paragraph-breaker call.
            #[cfg(target_os = "linux")]
            unsafe { libc::nice(10); }
            while let Ok(mut job) = receiver.recv() {
                // Rapid page turns/reflows only need the newest queued request.
                for newer in receiver.try_iter() { job = newer; }
                let request = &job.request;
                let current = || worker_running.load(Ordering::Relaxed)
                    && worker_latest.load(Ordering::Relaxed) == request.generation
                    && !job.cancel.load(Ordering::Relaxed);
                if !worker_running.load(Ordering::Relaxed) { break; }
                if !current() { continue; }
                let turns = count(request, &current, &job.cancel);
                if current() {
                    hub.send(Event::ChapterTurnsReady(reader, request.generation, request.page, turns)).ok();
                }
            }
        });
        Self { sender, latest, running, active_cancel: Mutex::new(None) }
    }

    pub fn request(&self, request: Request) {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut active = self.active_cancel.lock().unwrap();
        if let Some(previous) = active.replace(cancel.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        self.latest.store(request.generation, Ordering::Relaxed);
        self.sender.send(Job { request, cancel }).ok();
    }

    pub fn invalidate(&self) {
        if let Some(cancel) = self.active_cancel.lock().unwrap().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.latest.store(0, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(cancel) = self.active_cancel.lock().unwrap().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.running.store(false, Ordering::Relaxed);
        // Dropping the sender wakes an idle worker. Never join on the UI thread.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn request(generation: Id) -> Request {
        Request {
            generation,
            page: generation as usize,
            layout: Layout {
                path: PathBuf::new(), cache_root: PathBuf::new(), dims: (600, 800), dpi: 150,
                font_size: 12.0, font_family: DEFAULT_FONT_FAMILY.to_string(),
                font_path: "fonts".to_string(), margin_width: 4, margin_applied: true,
                progress_bar: true, line_height: 1.2, text_align: TextAlign::Justify,
                hyphen_penalty: 50, stretch_tolerance: 2.0,
                ignore_document_css: false, extra_css: String::new(),
            },
            toc: Vec::new(), extra_files: 2,
        }
    }

    #[test]
    fn slow_count_does_not_block_requests_and_only_latest_result_is_delivered() {
        let (hub, results) = mpsc::channel();
        let (entered_tx, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (cancel_tx, cancelled) = mpsc::channel();
        let worker = Worker::spawn(42, hub, move |request, _, cancel| {
            entered_tx.send(request.generation).unwrap();
            if request.generation == 1 {
                cancel_tx.send(cancel.clone()).unwrap();
                wait.recv().unwrap();
            }
            Some(request.page + 10)
        });
        worker.request(request(1));
        assert_eq!(entered.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        let first_cancel = cancelled.recv_timeout(Duration::from_secs(2)).unwrap();
        // These return even though the first count is still blocked.
        worker.request(request(2));
        worker.request(request(3));
        assert!(first_cancel.load(Ordering::Relaxed));
        release.send(()).unwrap();
        assert_eq!(entered.recv_timeout(Duration::from_secs(2)).unwrap(), 3);
        assert!(matches!(results.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::ChapterTurnsReady(42, 3, 3, Some(13))));
        assert!(results.try_recv().is_err());
    }

    #[test]
    fn reflow_invalidation_discards_an_in_flight_result() {
        let (hub, results) = mpsc::channel();
        let (entered_tx, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker = Worker::spawn(42, hub, move |_, current, _| {
            entered_tx.send(()).unwrap();
            wait.recv().unwrap();
            assert!(!current());
            Some(10)
        });
        worker.request(request(1));
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.invalidate();
        release.send(()).unwrap();
        drop(worker);
        assert!(matches!(results.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn closing_reader_does_not_wait_for_a_running_count() {
        let (hub, results) = mpsc::channel();
        let (entered_tx, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker = Worker::spawn(42, hub, move |_, current, _| {
            entered_tx.send(()).unwrap();
            wait.recv().unwrap();
            assert!(!current());
            Some(10)
        });
        worker.request(request(1));
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(worker);
        release.send(()).unwrap();
        assert!(matches!(results.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected)));
    }
}
