//! Foreground layout selections determine recency, never background reads or writes.
use super::{path_marker, queue_metadata, DiskCache, FileStamp, LayoutKey, WriterJob, DIRTY};
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LAYOUTS: usize = 5;
const HISTORY: &str = ".recent";

// Store times explicitly because FAT timestamps can tie during rapid changes.
#[derive(Default, Serialize, Deserialize)]
struct History {
    opened: u64,
    layouts: Vec<(u64, u64)>, // layout id, last selected in microseconds
}

impl History {
    fn read(dir: &Path) -> Self {
        File::open(dir.join(HISTORY))
            .ok()
            .and_then(|file| {
                bincode::DefaultOptions::new()
                    .with_fixint_encoding()
                    .with_limit(256)
                    .deserialize_from(file)
                    .ok()
            })
            .unwrap_or_default()
    }

    fn select(&mut self, id: u64, when: u64, opening: bool) {
        // Metadata jobs can arrive out of order if the writer queue was full.
        if opening || self.opened == 0 {
            self.opened = self.opened.max(when);
        }
        if let Some((_, last)) = self.layouts.iter_mut().find(|(key, _)| *key == id) {
            *last = (*last).max(when);
        } else {
            self.layouts.push((id, when));
        }
        self.layouts
            .sort_by_key(|&(_, last)| std::cmp::Reverse(last));
        self.layouts.truncate(MAX_LAYOUTS);
    }
}

fn micros(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

impl DiskCache {
    pub(in crate::document::epub) fn record_use(&self, key: &LayoutKey, opening: bool) {
        queue_metadata(WriterJob::Used(
            self.clone(),
            key.id(),
            micros(SystemTime::now()),
            opening,
        ));
    }

    pub(super) fn ensure_marker(&self) -> io::Result<()> {
        let path = self.directory.join(path_marker(&self.book_path));
        if !path.exists() {
            fs::write(path, self.book_path.as_os_str().as_bytes())?;
        }
        Ok(())
    }

    pub(super) fn mark_used(&self, id: u64, when: u64, opening: bool) -> io::Result<()> {
        let _guard = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
        if FileStamp::read(&self.book_path)? != self.book_stamp {
            return Ok(());
        }
        fs::create_dir_all(&self.directory)?;
        self.ensure_marker()?;
        let mut history = History::read(&self.directory);
        history.select(id, when, opening);
        let tmp = self.directory.join(".recent.tmp");
        fs::write(
            &tmp,
            bincode::serialize(&history).map_err(io::Error::other)?,
        )?;
        fs::rename(tmp, self.directory.join(HISTORY))
    }
}

fn layout_id(path: &Path) -> Option<u64> {
    let stem = path.file_stem()?.to_str()?;
    let key = match path.extension()?.to_str()? {
        "counts" => stem,
        "zst" => {
            let (index, key) = stem.split_once('-')?;
            index.parse::<usize>().ok()?;
            key
        }
        _ => return None,
    };
    (key.len() == 16)
        .then(|| u64::from_str_radix(key, 16).ok())
        .flatten()
}

#[derive(Default)]
struct LayoutFiles {
    bytes: u64,
    modified: u64,
    paths: Vec<PathBuf>,
}

// Retain paths for only one book at a time. A legacy cache has no history,
// so use its latest file timestamp until the next foreground open.
fn trim_book(dir: &Path) -> io::Result<(u64, u64)> {
    let history = History::read(dir);
    let mut layouts = BTreeMap::<u64, LayoutFiles>::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let Some(id) = layout_id(&path) else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let layout = layouts.entry(id).or_default();
        layout.bytes += meta.len();
        layout.modified = layout
            .modified
            .max(micros(meta.modified().unwrap_or(UNIX_EPOCH)));
        layout.paths.push(path);
    }
    let mut layouts: Vec<_> = layouts.into_iter().collect();
    layouts.sort_unstable_by_key(|(id, files)| {
        let last = history
            .layouts
            .iter()
            .find(|(key, _)| key == id)
            .map(|&(_, last)| last);
        std::cmp::Reverse((last, files.modified))
    });
    let mut bytes = 0;
    let mut modified = 0;
    for (rank, (_, layout)) in layouts.into_iter().enumerate() {
        if rank < MAX_LAYOUTS {
            bytes += layout.bytes;
            modified = modified.max(layout.modified);
        } else {
            for path in layout.paths {
                fs::remove_file(path)?;
            }
        }
    }
    Ok((
        if history.opened == 0 {
            modified
        } else {
            history.opened
        },
        bytes,
    ))
}

fn evict_book(dir: &Path) -> io::Result<()> {
    // Only remove cache-owned files, even if another file was copied here.
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if layout_id(&path).is_some()
            || name == HISTORY
            || name.to_string_lossy().starts_with(".path-")
        {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(dir).ok();
    Ok(())
}

pub(super) fn prune(root: &Path, limit: u64) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut books = Vec::new();
    let mut total = 0;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        if let Ok((opened, bytes)) = trim_book(&dir) {
            total += bytes;
            books.push((opened, dir, bytes));
        }
    }
    if total <= limit {
        return;
    }
    books.sort_unstable();
    for (_, dir, bytes) in books {
        if total <= limit {
            break;
        }
        if evict_book(&dir).is_ok() {
            total -= bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(home: &Path, name: &str) -> DiskCache {
        fs::create_dir_all(home).unwrap();
        let path = home.join(name);
        fs::write(&path, name).unwrap();
        DiskCache::new(home, &path).unwrap()
    }

    fn layout(book: &DiskCache, id: u64, complete: bool) {
        let dir = &book.directory;
        for index in 0..2 {
            fs::write(dir.join(format!("{index}-{id:016x}.zst")), [1; 10]).unwrap();
        }
        if complete {
            fs::write(dir.join(format!("{id:016x}.counts")), [2; 10]).unwrap();
        }
    }

    #[test]
    fn opening_history_alone_does_not_trigger_a_library_scan() {
        let home = std::env::temp_dir().join(format!("plato-clean-open-{}", std::process::id()));
        let disk = book(&home, "a.epub");
        let root = disk.directory.parent().unwrap();
        for id in 1..=6 {
            disk.mark_used(id, id, true).unwrap();
            layout(&disk, id, true);
        }
        let oldest = disk.directory.join("0000000000000001.counts");
        super::super::finish(root);
        assert!(oldest.exists());
        DIRTY.lock().unwrap().insert(root.to_owned());
        super::super::finish(root);
        assert!(!oldest.exists());
        assert!(!DIRTY.lock().unwrap().contains(root));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn last_five_selections_include_partial_layouts_and_reuse() {
        let home = std::env::temp_dir().join(format!("plato-layout-lru-{}", std::process::id()));
        let disk = book(&home, "a.epub");
        for id in 1..=5 {
            disk.mark_used(id, id, id == 1).unwrap();
            layout(&disk, id, true);
        }
        disk.mark_used(1, 6, false).unwrap();
        disk.mark_used(6, 7, false).unwrap();
        layout(&disk, 6, false);
        // A delayed write from an obsolete layout must not promote it.
        layout(&disk, 2, true);
        prune(&home.join(".layout-cache"), u64::MAX);
        let history = History::read(&disk.directory);
        assert_eq!(history.opened, 1);
        assert_eq!(history.layouts.len(), 5);
        for id in 1..=6 {
            for index in 0..2 {
                assert_eq!(
                    disk.directory
                        .join(format!("{index}-{id:016x}.zst"))
                        .exists(),
                    id != 2
                );
            }
            assert_eq!(
                disk.directory.join(format!("{id:016x}.counts")).exists(),
                id != 2 && id != 6
            );
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn budget_evicts_entire_least_recently_opened_book() {
        let home = std::env::temp_dir().join(format!("plato-book-lru-{}", std::process::id()));
        let a = book(&home, "a.epub");
        let b = book(&home, "longer.epub");
        a.mark_used(1, 100, true).unwrap();
        layout(&a, 1, true);
        b.mark_used(1, 200, true).unwrap();
        a.mark_used(1, 300, true).unwrap();
        b.mark_used(2, 400, false).unwrap();
        layout(&b, 1, true);
        layout(&b, 2, true);
        assert_eq!(History::read(&b.directory).opened, 200);
        prune(&home.join(".layout-cache"), 89);
        assert_eq!(trim_book(&a.directory).unwrap(), (300, 30));
        assert!(!b.directory.exists());
        assert!(a.book_path.exists() && b.book_path.exists());
        fs::remove_dir_all(home).unwrap();
    }
}
