//! One pass per layout. Navigation updates the priority between files.
use super::chapter_counter::Layout;
use crate::document::{epub, Document, TocEntry};
use crate::view::{Event, Hub, Id, ID_FEEDER};
use anyhow::Context;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
pub(super) struct Focus {
    pub generation: Id,
    pub page: usize,
    pub position: Option<(usize, usize)>,
    pub needs_count: bool,
}

pub(super) struct Pass {
    focus: Arc<Mutex<Focus>>,
    pub id: Id,
    cancel: Arc<AtomicBool>,
    // Disconnect on drop to wake a pending retry immediately.
    _wake: mpsc::Sender<()>,
}

impl Drop for Pass {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

// Only I/O failures can improve without changing the book or layout.
// Low space queues pruning, so allow one attempt after it has run.
fn retry_limit(error: &anyhow::Error) -> usize {
    use io::ErrorKind::*;
    let Some(error) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<io::Error>())
    else {
        return 0;
    };
    match error.kind() {
        StorageFull | QuotaExceeded => 1,
        InvalidData | InvalidInput | PermissionDenied | ReadOnlyFilesystem | FileTooLarge
        | Unsupported | NotADirectory | IsADirectory | UnexpectedEof => 0,
        _ => 3,
    }
}

impl Pass {
    pub fn prioritize(&self, focus: Focus) {
        *self.focus.lock().unwrap() = focus;
    }

    pub fn start(reader: Id, hub: Hub, layout: Layout, focus: Focus, toc: Vec<TocEntry>) -> Self {
        let id = ID_FEEDER.next();
        let mut delivered = None;
        Self::spawn(
            id,
            focus,
            Duration::from_secs(10),
            move |cancel, current| {
                let mut doc = layout
                    .try_open()
                    .with_context(|| format!("cannot open {}", layout.path.display()))?;
                doc.set_layout_cancel_token(Some(cancel.clone()));
                let index = doc.paginate_prioritized(&toc, |progress| {
                    let focus = *current.lock().unwrap();
                    let Some(position) = focus.position else {
                        return 0;
                    };
                    if focus.needs_count && delivered != Some(focus.generation) {
                        if let Some(turns) = progress.chapter_turns(position) {
                            hub.send(Event::ChapterTurnsReady(
                                reader,
                                focus.generation,
                                focus.page,
                                Some(turns),
                            ))
                            .ok();
                            delivered = Some(focus.generation);
                        }
                    }
                    position.0
                });
                drop(doc);
                epub::cache::finish_library(&layout.cache_root);
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let index =
                    index.with_context(|| format!("paginating {}", layout.path.display()))?;
                hub.send(Event::PaginationFinished(reader, id, index.into()))
                    .ok();
                Ok(())
            },
        )
    }

    fn spawn(
        id: Id,
        focus: Focus,
        mut retry: Duration,
        mut attempt: impl FnMut(&Arc<AtomicBool>, &Mutex<Focus>) -> anyhow::Result<()> + Send + 'static,
    ) -> Self {
        let (wake, receiver) = mpsc::channel();
        let focus = Arc::new(Mutex::new(focus));
        let pass = Self {
            id,
            focus: focus.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
            _wake: wake,
        };
        let cancel = pass.cancel.clone();
        thread::spawn(move || {
            #[cfg(target_os = "linux")]
            unsafe {
                libc::nice(10);
            }
            let mut retries = 0;
            while !cancel.load(Ordering::Relaxed) {
                let Err(error) = attempt(&cancel, &focus) else {
                    break;
                };
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                if retries >= retry_limit(&error) {
                    eprintln!("EPUB pagination stopped after {retries} retries: {error:#}");
                    break;
                }
                retries += 1;
                eprintln!("EPUB pagination retry {retries} in {retry:?}: {error:#}");
                if receiver.recv_timeout(retry) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
                retry *= 2;
            }
        });
        pass
    }
}

pub(super) fn turn_label(book: bool, turns: Option<usize>) -> String {
    match (book, turns) {
        (true, Some(n)) => format!("{n} ◆"),
        (true, None) => "--- ◆".into(),
        (false, Some(n)) => format!("{n} ➤"),
        (false, None) => "-- ➤".into(),
    }
}

// Convert spine lengths to inclusive suffix totals once per layout.
#[derive(Default)]
pub(super) struct BookTurns {
    remaining: Vec<usize>,
    chapters: Option<Vec<usize>>,
    preview_until: Option<Instant>,
    pub position: Option<(usize, usize)>,
}

impl BookTurns {
    pub fn has_counts(&self) -> bool {
        !self.remaining.is_empty()
    }

    pub fn preview(&mut self, hub: Hub, reader: Id, pass: Id) {
        let duration = Duration::from_secs(8);
        self.preview_until = Some(Instant::now() + duration);
        thread::spawn(move || {
            thread::sleep(duration);
            hub.send(Event::EndBookTurnsPreview(reader, pass)).ok();
        });
    }

    pub fn end_preview(&mut self) -> bool {
        self.preview_until.take().is_some()
    }

    pub fn showing_book(&self, selected: bool) -> bool {
        // The expiry event may be delivered while another view is on top.
        selected
            || self
                .preview_until
                .is_some_and(|until| Instant::now() < until)
    }

    pub fn has_chapter_index(&self) -> bool {
        self.chapters.is_some()
    }

    pub fn set_index(&mut self, index: &epub::PageIndex) {
        self.set_counts(&index.counts);
        self.chapters.clone_from(&index.chapters);
    }

    pub fn chapter_turns(&self) -> Option<usize> {
        let starts = self.chapters.as_ref()?;
        let total = *self.remaining.first()?;
        let page = total - 1 - self.turns()?;
        let next = starts.partition_point(|&start| start <= page);
        if next == 0 {
            return None;
        }
        Some(starts.get(next).copied().unwrap_or(total) - page - 1)
    }

    fn set_counts(&mut self, counts: &[usize]) {
        self.remaining.clear();
        let mut sum = 0usize;
        for &count in counts.iter().rev() {
            let Some(total) = sum.checked_add(count).filter(|_| count > 0) else {
                self.remaining.clear();
                return;
            };
            sum = total;
            self.remaining.push(sum);
        }
        self.remaining.reverse();
    }

    pub fn turns(&self) -> Option<usize> {
        let (spine, page) = self.position?;
        let total = *self.remaining.get(spine)?;
        let later = self.remaining.get(spine + 1).copied().unwrap_or(0);
        if page >= total - later {
            return None;
        }
        Some(total - page - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_labels_keep_the_selected_symbol_and_distinguish_zero() {
        assert_eq!(turn_label(false, None), "-- ➤");
        assert_eq!(turn_label(true, None), "--- ◆");
        assert_eq!(turn_label(false, Some(0)), "0 ➤");
        assert_eq!(turn_label(true, Some(0)), "0 ◆");
    }

    #[test]
    fn turns_exclude_current_screen_and_cross_spine_boundaries() {
        let mut book = BookTurns::default();
        book.position = Some((0, 0));
        assert_eq!(book.turns(), None);
        book.set_counts(&[2, 1, 3]);
        for (spine, page, turns) in [(0, 0, 5), (0, 1, 4), (1, 0, 3), (2, 0, 2), (2, 2, 0)] {
            book.position = Some((spine, page));
            assert_eq!(book.turns(), Some(turns));
        }
        book.set_counts(&[2, 0, 3]);
        assert_eq!(book.turns(), None);
    }

    #[test]
    fn chapter_turns_cross_unlimited_files_and_exclude_the_next_heading() {
        let mut book = BookTurns::default();
        book.set_index(&epub::PageIndex {
            counts: vec![3, 1, 1, 1, 1, 4],
            chapters: Some(vec![1, 9]),
        });
        for (spine, page, expected) in [
            (0, 0, None), // front matter
            (0, 1, Some(7)),
            (3, 0, Some(3)),
            (5, 1, Some(0)),
            (5, 2, Some(1)),
            (5, 3, Some(0)),
            (5, 4, None),
        ] {
            book.position = Some((spine, page));
            assert_eq!(book.chapter_turns(), expected);
        }
    }

    #[test]
    fn retries_without_navigation_until_complete() {
        let (tx, rx) = mpsc::channel();
        let mut attempts = 0;
        let _pass = Pass::spawn(
            42,
            Focus::default(),
            Duration::from_millis(1),
            move |_, _| {
                attempts += 1;
                tx.send(attempts).unwrap();
                if attempts == 3 {
                    Ok(())
                } else {
                    Err(io::Error::from(io::ErrorKind::Interrupted).into())
                }
            },
        );
        for expected in 1..=3 {
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
        }
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn stops_permanent_failures_and_bounds_transient_retries() {
        use io::ErrorKind::*;
        assert_eq!(retry_limit(&anyhow::anyhow!("invalid EPUB")), 0);
        for (kind, attempts) in [
            (InvalidData, 1),
            (FileTooLarge, 1),
            (PermissionDenied, 1),
            (StorageFull, 2),
            (Interrupted, 4),
        ] {
            let (tx, rx) = mpsc::channel();
            let _pass = Pass::spawn(
                42,
                Focus::default(),
                Duration::from_millis(1),
                move |_, _| {
                    tx.send(()).unwrap();
                    Err(io::Error::from(kind)).context("cannot cache spine")
                },
            );
            for _ in 0..attempts {
                rx.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(2)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
        }
    }

    #[test]
    fn dropping_layout_cancels_work_and_pending_retries() {
        let (tx, rx) = mpsc::channel();
        let pass = Pass::spawn(
            42,
            Focus::default(),
            Duration::from_secs(60),
            move |cancel, _| {
                tx.send(cancel.clone()).unwrap();
                Err(io::Error::from(io::ErrorKind::WouldBlock).into())
            },
        );
        let token = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(pass);
        assert!(token.load(Ordering::Relaxed));
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}
