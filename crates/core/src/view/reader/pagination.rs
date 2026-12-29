//! One background pass per layout, independent of page and chapter requests.
use super::chapter_counter::Layout;
use crate::document::{epub, Document};
use crate::view::{Hub, Id, ID_FEEDER};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

pub(super) struct Pass {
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

impl Pass {
    pub fn start(reader: Id, hub: Hub, layout: Layout, page: usize) -> Self {
        let id = ID_FEEDER.next();
        Self::spawn(id, Duration::from_secs(10), move |cancel| {
            let Some(mut doc) = layout.open() else {
                return false;
            };
            doc.set_layout_cancel_token(Some(cancel.clone()));
            let counts = doc.paginate_idle(page);
            drop(doc);
            let cancelled = cancel.load(Ordering::Relaxed);
            epub::cache::finish_library(&layout.cache_root, counts.is_some());
            if cancelled {
                return true;
            }
            let Some(counts) = counts else {
                return false;
            };
            hub.send(crate::view::Event::PaginationFinished(
                reader,
                id,
                counts.into(),
            ))
            .ok();
            true
        })
    }

    fn spawn(
        id: Id,
        mut retry: Duration,
        mut attempt: impl FnMut(&Arc<AtomicBool>) -> bool + Send + 'static,
    ) -> Self {
        let (wake, receiver) = mpsc::channel();
        let pass = Self {
            id,
            cancel: Arc::new(AtomicBool::new(false)),
            _wake: wake,
        };
        let cancel = pass.cancel.clone();
        thread::spawn(move || {
            #[cfg(target_os = "linux")]
            unsafe {
                libc::nice(10);
            }
            while !cancel.load(Ordering::Relaxed) && !attempt(&cancel) {
                // A transient open/write failure should not require another page turn.
                // Back off for persistent failures such as a full filesystem.
                if receiver.recv_timeout(retry) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
                retry = (retry * 2).min(Duration::from_secs(120));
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
    preview_until: Option<Instant>,
    pub position: Option<(usize, usize)>,
}

impl BookTurns {
    pub fn has_counts(&self) -> bool {
        !self.remaining.is_empty()
    }

    pub fn preview(&mut self, hub: Hub, reader: Id, pass: Id) {
        let duration = Duration::from_secs(3);
        self.preview_until = Some(Instant::now() + duration);
        thread::spawn(move || {
            thread::sleep(duration);
            hub.send(crate::view::Event::EndBookTurnsPreview(reader, pass))
                .ok();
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

    pub fn set_counts(&mut self, counts: &[usize]) {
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
    fn retries_without_navigation_until_complete() {
        let (tx, rx) = mpsc::channel();
        let mut attempts = 0;
        let _pass = Pass::spawn(42, Duration::from_millis(1), move |_| {
            attempts += 1;
            tx.send(attempts).unwrap();
            attempts == 3
        });
        for expected in 1..=3 {
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
        }
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn dropping_layout_cancels_work_and_pending_retries() {
        let (tx, rx) = mpsc::channel();
        let pass = Pass::spawn(42, Duration::from_secs(60), move |cancel| {
            tx.send(cancel.clone()).unwrap();
            false
        });
        let token = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(pass);
        assert!(token.load(Ordering::Relaxed));
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}
