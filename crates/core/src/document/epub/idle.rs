use super::{cache::Reservation, cached_page_index, EpubDocument};
use crate::document::{Location, TocEntry};
use anyhow::{ensure, Context};
use std::collections::BTreeSet;
use std::ops::Bound::{Excluded, Unbounded};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageIndex {
    pub counts: Vec<usize>,
    // None means the counts predate the current TOC. An empty list means
    // there are no reliable chapter boundaries, so use local lookahead.
    pub chapters: Option<Vec<usize>>,
}

enum Target<'a> {
    File,
    Anchor(&'a str),
    Offset(usize),
}

// File-relative positions stay valid when the reader jumps ahead of the
// pass. No need to know how many screens precede the current chapter.
pub(crate) struct Progress {
    counts: Vec<usize>,
    pending: BTreeSet<usize>,
    starts: BTreeSet<(usize, usize)>,
    first_target: Option<usize>,
    invalid: BTreeSet<usize>,
}

impl Progress {
    fn new(total: usize, targets: &[Vec<Target<'_>>]) -> Self {
        let mut starts = BTreeSet::new();
        for (index, entries) in targets.iter().enumerate() {
            // A file-level link is a boundary even before the file is laid out.
            if entries.iter().any(|t| matches!(t, Target::File)) {
                starts.insert((index, 0));
            }
        }
        Self {
            counts: vec![0; total],
            pending: (0..total).collect(),
            starts,
            first_target: targets.iter().position(|v| !v.is_empty()),
            invalid: BTreeSet::new(),
        }
    }

    fn next(&self, priority: usize) -> Option<usize> {
        self.pending
            .range(priority..)
            .next()
            .or_else(|| self.pending.first())
            .copied()
    }

    pub(crate) fn chapter_turns(&self, position: (usize, usize)) -> Option<usize> {
        let (file, screen) = position;
        if screen >= *self.counts.get(file)? {
            return None;
        }
        // A TOC entry in an earlier file establishes chapter ownership even
        // if we haven't wrapped around to that file yet.
        if self.first_target? >= file && self.starts.range(..=position).next_back().is_none() {
            return None;
        }
        let (boundary, heading) = self
            .starts
            .range((Excluded(position), Unbounded))
            .next()
            .copied()
            .unwrap_or((self.counts.len(), 0));
        let end = boundary + usize::from(heading > 0);
        if self.pending.range(file..end).next().is_some()
            || self.invalid.range(file..end).next().is_some()
        {
            return None;
        }
        self.counts[file..boundary]
            .iter()
            .copied()
            .try_fold(heading, usize::checked_add)?
            .checked_sub(screen + 1)
    }
}

impl EpubDocument {
    fn chapter_targets<'a>(&self, toc: &'a [TocEntry]) -> Vec<Vec<Target<'a>>> {
        let mut targets: Vec<Vec<_>> = (0..self.spine.len()).map(|_| Vec::new()).collect();
        let mut pending: Vec<_> = toc.iter().collect();
        while let Some(entry) = pending.pop() {
            pending.extend(&entry.children);
            match &entry.location {
                Location::Uri(uri) => {
                    let (name, fragment) = uri.split_once('#').unwrap_or((uri, ""));
                    if let Some((index, _)) = self.vertebra_coordinates_from_name(name) {
                        targets[index].push(if fragment.is_empty() {
                            Target::File
                        } else {
                            Target::Anchor(fragment)
                        });
                    }
                }
                Location::Exact(offset) => {
                    if let Some((index, start)) = self.vertebra_coordinates(*offset) {
                        targets[index].push(if start == *offset {
                            Target::File
                        } else {
                            Target::Offset(*offset)
                        });
                    }
                }
                _ => (),
            }
        }
        targets
    }

    // Poll navigation between files, including after the final file. A jump
    // changes only the order of unfinished work, never the layout in flight.
    pub(crate) fn paginate_prioritized(
        &mut self,
        toc: &[TocEntry],
        mut priority: impl FnMut(&Progress) -> usize,
    ) -> anyhow::Result<PageIndex> {
        ensure!(!self.layout_cancelled(), "pagination cancelled");
        let key = self.disk_key().context("layout cache unavailable")?;
        let disk = self
            .disk_cache
            .clone()
            .context("layout cache unavailable")?;
        let total = self.spine.len();
        // A concurrent or previously interrupted pass can finish between
        // the foreground check and our open. Trust a complete matching index.
        let previous = match disk.read_counts(&key, total, toc) {
            Some(index) if index.chapters.is_some() => return Ok(index),
            other => other,
        };
        let targets = self.chapter_targets(toc);
        let mut progress = Progress::new(total, &targets);
        let mut offset = 0;
        let offsets: Vec<_> = self
            .spine
            .iter()
            .map(|chunk| {
                let start = offset;
                offset += chunk.size;
                start
            })
            .collect();
        loop {
            ensure!(!self.layout_cancelled(), "pagination cancelled");
            let Some(index) = progress.next(priority(&progress)) else {
                break;
            };
            progress.pending.remove(&index);
            let start = offsets[index];
            // The visible file normally has a queued foreground write. Join
            // it and reuse the header unless a heading needs the display list.
            let path = disk.entry_path(&key, index);
            let reservation = Reservation::acquire(path.clone(), self.cancel_token.as_deref())
                .context("pagination cancelled")?;
            let entries = &targets[index];
            let need_pages = entries.iter().any(|target| !matches!(target, Target::File));
            if !need_pages && path.is_file() {
                if let Some(n) = previous
                    .as_ref()
                    .map(|v| v.counts[index])
                    .or_else(|| disk.read_count(&key, index, &self.spine[index]))
                {
                    progress.counts[index] = n;
                    continue;
                }
            }

            self.engine.load_fonts();
            self.ensure_reserved_pages(index, start, Some(reservation));
            let pages = self
                .cache
                .remove(&index)
                .with_context(|| format!("cannot lay out spine {index}"))?;
            progress.counts[index] = pages.len();
            for target in entries {
                let offset = match target {
                    Target::File => continue,
                    Target::Anchor(fragment) => self
                        .chapter_anchors
                        .get(&index)
                        .and_then(|anchors| anchors.get(*fragment))
                        .copied(),
                    Target::Offset(offset) => Some(*offset),
                };
                if let Some(screen) = offset.and_then(|n| cached_page_index(&pages, n)) {
                    progress.starts.insert((index, screen));
                } else {
                    // Never count across a heading we couldn't resolve.
                    progress.invalid.insert(index);
                }
            }
            drop(pages);
            self.chapter_anchors.remove(&index);
            self.content_start_anchors.remove(&index);
            let job = self.pending_writes.pop();
            ensure!(!self.layout_cancelled(), "pagination cancelled");
            // Limit the worker to one display list at a time. A foreground
            // write can also have won the race since the header check.
            if let Some(job) = job {
                job.write()
                    .with_context(|| format!("cannot cache spine {index}"))?;
            } else {
                path.metadata()
                    .with_context(|| format!("missing cached spine {index}"))?;
            }
        }
        let counts = progress.counts;
        ensure!(!self.layout_cancelled(), "pagination cancelled");
        ensure!(!counts.contains(&0), "empty EPUB spine layout");
        let chapters = if !progress.invalid.is_empty() {
            Vec::new()
        } else {
            // The pass wraps at the end of the book. Convert to absolute
            // screen numbers only after all preceding lengths are known.
            let mut prefix = Vec::with_capacity(total);
            let mut sum = 0usize;
            for &count in &counts {
                prefix.push(sum);
                sum = sum.checked_add(count).context("page count overflow")?;
            }
            progress
                .starts
                .into_iter()
                .map(|(index, screen)| prefix[index] + screen)
                .collect()
        };
        let index = PageIndex {
            counts,
            chapters: Some(chapters),
        };
        disk.write_counts(&key, &index, toc)
            .context("cannot cache EPUB page index")?;
        Ok(index)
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

    impl EpubDocument {
        fn paginate_idle(&mut self, page: usize, toc: &[TocEntry]) -> Option<PageIndex> {
            let (index, _) = self.vertebra_coordinates(page)?;
            self.paginate_prioritized(toc, |_| index).ok()
        }
    }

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
        let handle = std::thread::spawn(move || tx.send(idle.paginate_idle(0, &[])).unwrap());
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        chapter.flush_layout_cache();
        let counts = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        handle.join().unwrap();
        assert_eq!(counts.unwrap().counts, vec![expected]);
        assert!(path.is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn jumps_prioritize_unfinished_files_and_keep_completed_chapter_work() {
        let root = std::env::temp_dir().join(format!("plato-priority-{}", std::process::id()));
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
        doc.spine.truncate(1);
        for _ in 1..12 {
            doc.spine.push(Chunk {
                path: doc.spine[0].path.clone(),
                size: doc.spine[0].size,
            });
        }
        let toc = [0, 6, 10].map(|index| TocEntry {
            title: String::new(),
            location: Location::Exact(doc.offset(index)),
            index,
            children: vec![],
        });
        // Jump to the middle of the second chapter before processing its
        // heading file, then back to the first chapter once the count arrives.
        let mut order = Vec::new();
        let complete = doc
            .paginate_prioritized(&toc, |progress| {
                let focus = match order.len() {
                    2..=4 => 7,
                    _ => 0,
                };
                if order.len() == 4 {
                    assert_eq!(progress.chapter_turns((7, 0)), None);
                }
                if order.len() == 5 {
                    assert_eq!(
                        progress.chapter_turns((7, 0)),
                        Some(3 * progress.counts[7] - 1)
                    );
                    assert_eq!(progress.chapter_turns((0, 0)), None);
                    assert!(progress.pending.contains(&10));
                }
                if order.len() == 9 {
                    assert_eq!(
                        progress.chapter_turns((0, 0)),
                        Some(6 * progress.counts[0] - 1)
                    );
                    assert!(progress.pending.contains(&6));
                }
                if let Some(index) = progress.next(focus) {
                    order.push(index);
                }
                focus
            })
            .unwrap();
        assert_eq!(order, [0, 1, 7, 8, 9, 2, 3, 4, 5, 6, 10, 11]);
        let n = complete.counts[0];
        assert_eq!(complete.chapters, Some(vec![0, 6 * n, 10 * n]));
        assert!(doc.cache.is_empty() && doc.pending_writes.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interior_heading_requires_its_file_and_unresolved_links_block_only_the_gap() {
        let mut p = Progress::new(
            5,
            &[
                vec![Target::File],
                vec![],
                vec![Target::Anchor("part")],
                vec![Target::File],
                vec![],
            ],
        );
        p.counts = vec![2, 4, 0, 0, 0];
        p.pending = [2, 3, 4].into_iter().collect();
        assert_eq!(p.chapter_turns((0, 1)), None);
        p.counts[2] = 5;
        p.pending.remove(&2);
        p.starts.insert((2, 3));
        assert_eq!(p.chapter_turns((0, 1)), Some(7));
        assert_eq!(p.chapter_turns((2, 2)), Some(0));
        assert_eq!(p.chapter_turns((2, 3)), Some(1));
        p.invalid.insert(1);
        assert_eq!(p.chapter_turns((0, 1)), None);
        assert_eq!(p.chapter_turns((2, 3)), Some(1));
        p.counts[3..].copy_from_slice(&[2, 1]);
        p.pending.clear();
        assert_eq!(p.chapter_turns((3, 0)), Some(2));
        assert_eq!(p.chapter_turns((4, 0)), Some(0));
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
    fn legacy_index_upgrades_from_cached_anchors_and_search_reuses_one_spine() {
        let root = std::env::temp_dir().join(format!("plato-index-{}", std::process::id()));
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
            doc.layout(400, 500, 11.0, 300);
            doc
        };
        let mut doc = open();
        let mut index = doc.paginate_idle(0, &[]).unwrap();
        let key = doc.disk_key().unwrap();
        let disk = doc.disk_cache.clone().unwrap();
        let spine = index.counts.iter().position(|&n| n > 1).unwrap();
        let start = doc.offset(spine);
        let path = doc.spine[spine].path.clone();
        // Seed an anchor only on disk. Rebuilding from source would lose it.
        fs::remove_file(disk.entry_path(&key, spine)).unwrap();
        doc.ensure_pages(spine, start);
        let mut write = doc.pending_writes.pop().unwrap();
        let anchor = write.pages[1][0].offset();
        write.anchors.insert("cached-heading".into(), anchor);
        write.write().unwrap();
        drop(write);
        index.chapters = None;
        disk.write_counts(&key, &index, &[]).unwrap();
        let entry = |location| TocEntry {
            title: String::new(),
            location,
            index: 0,
            children: vec![],
        };
        let mut toc = vec![entry(Location::Uri(path.clone()))];
        toc[0].children = vec![
            entry(Location::Uri(format!("{path}#cached-heading"))),
            entry(Location::Exact(anchor)),
        ];
        let mut worker = open();
        assert_eq!(worker.cached_page_index(&toc).unwrap(), index);
        let upgraded = worker.paginate_idle(start, &toc).unwrap();
        let first: usize = index.counts[..spine].iter().sum();
        assert_eq!(upgraded.chapters, Some(vec![first, first + 1]));
        assert_eq!(open().cached_page_index(&toc).unwrap(), upgraded);
        assert_eq!(open().cached_page_index(&[]).unwrap(), index);
        toc[0]
            .children
            .push(entry(Location::Uri(format!("{path}#missing"))));
        assert_eq!(
            worker.paginate_idle(0, &toc).unwrap().chapters,
            Some(vec![])
        );

        let mut search = open();
        search.prepare_for_search();
        assert!(search.words(Location::Exact(start)).is_some());
        assert_eq!(search.chapter_anchors[&spine]["cached-heading"], anchor);
        let other = (spine + 1) % index.counts.len();
        assert_ne!(other, spine);
        fs::remove_file(disk.entry_path(&key, other)).unwrap();
        assert!(search
            .words(Location::Exact(search.offset(other)))
            .is_some());
        assert_eq!(search.cache.len(), 1);
        assert!(!search.chapter_anchors.contains_key(&spine));
        assert!(search.pending_writes.is_empty());
        assert!(!disk.entry_path(&key, other).exists());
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
        assert!(doc.paginate_idle(page, &[]).is_none());
        assert!(doc.cached_page_index(&[]).is_none());
        token.store(false, Ordering::Relaxed);
        let counts = doc.paginate_idle(page, &[]).unwrap();
        assert_eq!(counts.counts.len(), 3);
        assert!(doc.cache.is_empty() && doc.pending_writes.is_empty());
        assert!(doc.chapter_anchors.is_empty() && doc.content_start_anchors.is_empty());
        let mut reopened = open();
        assert_eq!(reopened.cached_page_index(&[]).unwrap(), counts);
        let key = reopened.disk_key().unwrap();
        let path = reopened.disk_cache.as_ref().unwrap().entry_path(&key, 2);
        fs::remove_file(&path).unwrap();
        let warm = reopened.paginate_prioritized(&[], |_| panic!("unexpected warm scan"));
        assert_eq!(warm.unwrap(), counts);
        assert!(!path.exists());
        // The index stays usable and a foreground visit repairs only the missing file.
        reopened.ensure_pages(2, reopened.offset(2));
        reopened.pending_writes.pop().unwrap().write().unwrap();
        assert!(path.exists());
        reopened.clear_page_cache();
        // Recover a missing or damaged index from existing cache headers.
        let dir = reopened.disk_cache.as_ref().unwrap().directory.clone();
        let index = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|ext| ext == "counts"))
            .unwrap();
        fs::write(index, b"bad").unwrap();
        assert!(reopened.cached_page_index(&[]).is_none());
        let recovered = reopened.paginate_idle(page, &[]);
        assert_eq!(recovered.unwrap(), counts);
        assert_eq!(reopened.cached_page_index(&[]).unwrap(), counts);
        for i in 0..3 {
            assert!(reopened.load_cached_spine(i));
            assert_eq!(reopened.rendered_position(reopened.offset(i)), Some((i, 0)));
            assert_eq!(reopened.cache[&i].len(), counts.counts[i]);
            let mut fresh = open();
            let pages = fresh.build_display_list(i, fresh.offset(i));
            assert_eq!(pages.len(), reopened.cache[&i].len());
            assert_eq!(fresh.chapter_anchors[&i], reopened.chapter_anchors[&i]);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
