//! Chapter counts run on an independent document, never the reader's mutex.
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use crate::document::{Document, Location, TocEntry, open};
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
    fn open(&self) -> Option<Box<dyn Document>> {
        let mut doc = open(&self.path)?;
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
        Some(doc)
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
    sender: mpsc::Sender<Request>,
    latest: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
}

impl Worker {
    pub fn new(reader: Id, hub: Hub) -> Self {
        let mut layout = None;
        let mut document = None;
        Self::spawn(reader, hub, move |request, current| {
            if layout.as_ref() != Some(&request.layout) {
                document = request.layout.open();
                layout = Some(request.layout.clone());
            }
            document.as_mut().and_then(|doc| {
                doc.resolve_location(Location::Exact(request.page))?;
                if !current() { return None; }
                let turns = doc.chapter_turns(request.page, &request.toc, request.extra_files);
                if current() { doc.flush_layout_cache(); }
                turns
            })
        })
    }

    fn spawn<F>(reader: Id, hub: Hub, mut count: F) -> Self
    where F: FnMut(&Request, &dyn Fn() -> bool) -> Option<usize> + Send + 'static {
        let (sender, receiver) = mpsc::channel::<Request>();
        let latest = Arc::new(AtomicU64::new(0));
        let running = Arc::new(AtomicBool::new(true));
        let worker_latest = latest.clone();
        let worker_running = running.clone();
        thread::spawn(move || {
            while let Ok(mut request) = receiver.recv() {
                // Rapid page turns/reflows only need the newest queued request.
                for newer in receiver.try_iter() { request = newer; }
                let current = || worker_running.load(Ordering::Relaxed)
                    && worker_latest.load(Ordering::Relaxed) == request.generation;
                if !worker_running.load(Ordering::Relaxed) { break; }
                if !current() { continue; }
                let turns = count(&request, &current);
                if current() {
                    hub.send(Event::ChapterTurnsReady(reader, request.generation, request.page, turns)).ok();
                }
            }
        });
        Self { sender, latest, running }
    }

    pub fn request(&self, request: Request) {
        self.latest.store(request.generation, Ordering::Relaxed);
        self.sender.send(request).ok();
    }

    pub fn invalidate(&self) {
        self.latest.store(0, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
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
        let worker = Worker::spawn(42, hub, move |request, _| {
            entered_tx.send(request.generation).unwrap();
            if request.generation == 1 { wait.recv().unwrap(); }
            Some(request.page + 10)
        });
        worker.request(request(1));
        assert_eq!(entered.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        // These return even though the first count is still blocked.
        worker.request(request(2));
        worker.request(request(3));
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
        let worker = Worker::spawn(42, hub, move |_, current| {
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
        let worker = Worker::spawn(42, hub, move |_, current| {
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
