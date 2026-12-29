use super::{cache::Reservation, EpubDocument};

impl EpubDocument {
    // Visit each spine once on an independent document, starting just ahead
    // of the reader. Only publish a count when every spine is accounted for.
    pub(crate) fn paginate_idle(&mut self, page: usize) -> Option<Vec<usize>> {
        let (current, start) = self.vertebra_coordinates(page)?;
        if self.layout_cancelled() {
            return None;
        }
        let key = self.disk_key()?;
        let disk = self.disk_cache.clone()?;
        let total = self.spine.len();
        let previous = disk.read_counts(&key, total);
        let mut counts = vec![0; total];
        let mut offset = start + self.spine[current].size;
        for index in (current + 1..total).chain(0..=current) {
            if self.layout_cancelled() {
                return None;
            }
            if index == 0 {
                offset = 0;
            }
            let start = offset;
            offset += self.spine[index].size;
            // Wait for the chapter worker or a queued foreground write. A
            // published header gives us the count without loading all pages.
            let path = disk.entry_path(&key, index);
            let reservation = Reservation::acquire(path.clone(), self.cancel_token.as_deref())?;
            if path.is_file() {
                if let Some(n) = previous
                    .as_ref()
                    .map(|v| v[index])
                    .or_else(|| disk.read_count(&key, index, &self.spine[index]))
                {
                    counts[index] = n;
                    continue;
                }
            }

            self.engine.load_fonts();
            self.ensure_reserved_pages(index, start, Some(reservation));
            counts[index] = self.cache.remove(&index)?.len();
            self.chapter_anchors.remove(&index);
            self.content_start_anchors.remove(&index);
            let job = self.pending_writes.pop();
            if self.layout_cancelled() {
                return None;
            }
            // Limit the worker to one display list at a time. A foreground
            // write can also have won the race since the header check.
            if let Some(job) = job {
                if let Err(error) = job.write() {
                    eprintln!("Can't cache EPUB spine {index}: {error}");
                    return None;
                }
            } else if !path.is_file() {
                return None;
            }
        }
        if self.layout_cancelled() || counts.contains(&0) {
            return None;
        }
        if previous.as_ref() != Some(&counts) {
            if let Err(error) = disk.write_counts(&key, &counts) {
                eprintln!("Can't cache EPUB page counts: {error}");
                return None;
            }
        }
        Some(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{epub::Chunk, Document};
    use std::fs;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[test]
    fn book_worker_reuses_an_unpublished_chapter_layout() {
        use std::sync::mpsc;
        use std::time::Duration;
        let root = std::env::temp_dir().join(format!("plato-overlap-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let book = root.join("book.epub");
        fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../contrib/unicode_test.epub"
            ),
            &book,
        )
        .unwrap();
        let open = || {
            let mut doc = EpubDocument::new(&book).unwrap();
            doc.engine.load_test_fonts();
            doc.set_layout_cache_root(&root);
            doc.layout(600, 800, 11.0, 300);
            doc.spine.truncate(1);
            doc.set_layout_cancel_token(Some(Arc::new(AtomicBool::new(false))));
            doc
        };
        let mut chapter = open();
        chapter.ensure_pages(0, 0);
        let expected = chapter.cache[&0].len();
        let job = &chapter.pending_writes[0];
        let path = job.disk.entry_path(&job.key, 0);
        assert!(!path.exists());
        assert!(Reservation::acquire(path.clone(), None).is_none());

        let mut idle = open();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || tx.send(idle.paginate_idle(0)).unwrap());
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        chapter.flush_layout_cache();
        let counts = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        handle.join().unwrap();
        assert_eq!(counts, Some(vec![expected]));
        assert!(path.is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn chapter_batch_larger_than_writer_queue_is_persisted() {
        let root = std::env::temp_dir().join(format!("plato-lookahead-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let book = root.join("book.epub");
        fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../contrib/unicode_test.epub"
            ),
            &book,
        )
        .unwrap();
        let mut doc = EpubDocument::new(&book).unwrap();
        doc.engine.load_test_fonts();
        doc.set_layout_cache_root(&root);
        doc.layout(600, 800, 11.0, 300);
        doc.set_layout_cancel_token(Some(Arc::new(AtomicBool::new(false))));
        doc.spine.truncate(1);
        for _ in 1..12 {
            doc.spine.push(Chunk {
                path: doc.spine[0].path.clone(),
                size: doc.spine[0].size,
            });
        }
        for index in 0..12 {
            doc.ensure_pages(index, doc.offset(index));
        }
        assert_eq!(doc.pending_writes.len(), 12);
        let last = doc.pending_writes.last().unwrap();
        let path = last.disk.entry_path(&last.key, last.index);
        doc.flush_layout_cache();
        // The writer publishes in FIFO order by atomic rename.
        for _ in 0..300 {
            if path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        doc.clear_page_cache();
        for index in 0..12 {
            assert!(doc.load_cached_spine(index));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_then_resumed_pass_wraps_and_reuses_disk_layouts() {
        let root = std::env::temp_dir().join(format!("plato-idle-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let book = root.join("book.epub");
        fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../contrib/unicode_test.epub"
            ),
            &book,
        )
        .unwrap();
        let open = || {
            let mut doc = EpubDocument::new(&book).unwrap();
            doc.engine.load_test_fonts();
            doc.set_layout_cache_root(&root);
            doc.layout(600, 800, 11.0, 300);
            doc.spine.truncate(1);
            for _ in 0..2 {
                doc.spine.push(Chunk {
                    path: doc.spine[0].path.clone(),
                    size: doc.spine[0].size,
                });
            }
            doc
        };
        let mut doc = open();
        let page = doc.offset(1);
        let token = Arc::new(AtomicBool::new(true));
        doc.set_layout_cancel_token(Some(token.clone()));
        assert!(doc.paginate_idle(page).is_none());
        assert!(doc.cached_page_counts().is_none());
        token.store(false, Ordering::Relaxed);
        let counts = doc.paginate_idle(page).unwrap();
        assert_eq!(counts.len(), 3);
        assert!(doc.cache.is_empty() && doc.pending_writes.is_empty());
        assert!(doc.chapter_anchors.is_empty() && doc.content_start_anchors.is_empty());
        let mut reopened = open();
        assert_eq!(reopened.cached_page_counts().unwrap(), counts);
        let warm = reopened.paginate_idle(page);
        assert_eq!(warm.unwrap(), counts);
        // Recover a missing or damaged index from existing cache headers.
        let dir = reopened.disk_cache.as_ref().unwrap().directory.clone();
        let index = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|ext| ext == "counts"))
            .unwrap();
        fs::write(index, b"bad").unwrap();
        assert!(reopened.cached_page_counts().is_none());
        let recovered = reopened.paginate_idle(page);
        assert_eq!(recovered.unwrap(), counts);
        assert_eq!(reopened.cached_page_counts().unwrap(), counts);
        for i in 0..3 {
            assert!(reopened.load_cached_spine(i));
            assert_eq!(reopened.rendered_position(reopened.offset(i)), Some((i, 0)));
            assert_eq!(reopened.cache[&i].len(), counts[i]);
            let mut fresh = open();
            let pages = fresh.build_display_list(i, fresh.offset(i));
            assert_eq!(pages.len(), reopened.cache[&i].len());
            assert_eq!(fresh.chapter_anchors[&i], reopened.chapter_anchors[&i]);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
