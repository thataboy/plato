use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc::{self, SyncSender}};
use std::time::{Duration, UNIX_EPOCH};
use bincode::Options;
use serde::{Deserialize, Serialize};
use crate::document::html::engine::Page;
use crate::metadata::TextAlign;
use crate::helpers::{Fingerprint, Fp};
use crate::library::{FAT32_EPOCH_FILENAME, LAYOUT_CACHE_DIRNAME};

use super::{AnchorOffsets, PageIndex};
use crate::document::TocEntry;

mod retention;
use self::retention::prune;

const CACHE_FORMAT: u32 = 2;
const MAX_SPINE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DECODED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static WRITER: OnceLock<SyncSender<WriterJob>> = OnceLock::new();
// Serialize direct idle writes with queued writes and end-of-session pruning.
static DIRTY: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

// Coordinate only identical spine/layout paths. No parsing, disk I/O or
// channel sends occur under this mutex. The UI never waits for a producer.
static IN_FLIGHT: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());
static PUBLISHED: std::sync::Condvar = std::sync::Condvar::new();

pub(super) struct Reservation(PathBuf);

impl Reservation {
    pub(super) fn acquire(path: PathBuf, cancel: Option<&AtomicBool>) -> Option<Self> {
        let mut busy = IN_FLIGHT.lock().unwrap();
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) { return None; }
            if !busy.contains(&path) { break; }
            cancel?; // Nonblocking foreground submission.
            // Cancellation does not signal this condition variable.
            busy = PUBLISHED.wait_timeout(busy, Duration::from_millis(50)).unwrap().0;
        }
        busy.insert(path.clone());
        Some(Self(path))
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        IN_FLIGHT.lock().unwrap().remove(&self.0);
        PUBLISHED.notify_all();
    }
}

enum WriterJob {
    Save(PendingWrite),
    Finish(PathBuf),
    Used(DiskCache, u64, u64, bool),
}

fn available(root: &Path) -> io::Result<u64> {
    let stat = nix::sys::statvfs::statvfs(root).map_err(io::Error::from)?;
    Ok((stat.blocks_available() as u64).saturating_mul(stat.fragment_size() as u64))
}

fn budget(free: u64) -> u64 {
    (free.saturating_mul(33) / 100).min(MAX_TOTAL_BYTES)
}

// Keep the final scan ordered behind all queued saves, even when the queue
// is full. The reader never waits for the channel or for filesystem I/O.
pub(crate) fn finish_library(home: &Path) {
    let root = home.join(LAYOUT_CACHE_DIRNAME);
    queue_metadata(WriterJob::Finish(root));
}

fn queue_metadata(job: WriterJob) {
    if let Err(mpsc::TrySendError::Full(job)) = writer().try_send(job) {
        std::thread::spawn(move || { writer().send(job).ok(); });
    }
}

fn finish(root: &Path) {
    let mut dirty = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
    if !dirty.contains(root) { return; }
    if let Ok(free) = available(root) {
        prune(root, budget(free));
        dirty.remove(root);
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct FileStamp {
    len: u64,
    seconds: u64,
    nanos: u32,
}

impl FileStamp {
    fn read(path: &Path) -> io::Result<Self> {
        let metadata = path.metadata()?;
        let modified = metadata.modified()?.duration_since(UNIX_EPOCH)
            .map_err(|_| io::Error::other("file timestamp predates Unix epoch"))?;
        Ok(Self { len: metadata.len(), seconds: modified.as_secs(), nanos: modified.subsec_nanos() })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct LayoutKey {
    format: u32,
    word_size: u8,
    book_path: Vec<u8>,
    book_stamp: FileStamp,
    pub width: u32,
    pub height: u32,
    pub dpi: u16,
    pub font_size_bits: u32,
    pub margin: [i32; 4],
    pub text_align: TextAlign,
    pub line_height_bits: u32,
    pub hyphen_penalty: i32,
    pub stretch_tolerance_bits: u32,
    pub ignore_document_css: bool,
    tweak_rules: Vec<u8>,
    pub font_family: Option<(String, String)>,
    resources: Vec<(Vec<u8>, FileStamp)>,
}

impl LayoutKey {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(book_path: &Path, book_stamp: FileStamp,
                      dims: (u32, u32), dpi: u16, font_size: f32, margin: [i32; 4],
                      text_align: TextAlign, line_height: f32, hyphen_penalty: i32,
                      stretch_tolerance: f32, ignore_document_css: bool,
                      extra_css: Option<String>, font_family: Option<(String, String)>) -> io::Result<Self> {
        let mut resources = Vec::new();
        for path in [Path::new("css/epub.css"), Path::new("css/epub-user.css")] {
            if path.exists() { resources.push((path.as_os_str().as_bytes().to_vec(), FileStamp::read(path)?)); }
        }
        Ok(Self {
            format: CACHE_FORMAT,
            word_size: std::mem::size_of::<usize>() as u8,
            book_path: book_path.as_os_str().as_bytes().to_vec(),
            book_stamp,
            width: dims.0,
            height: dims.1,
            dpi,
            font_size_bits: font_size.to_bits(),
            margin,
            text_align,
            line_height_bits: line_height.to_bits(),
            hyphen_penalty,
            stretch_tolerance_bits: stretch_tolerance.to_bits(),
            ignore_document_css,
            // Use the same parser as the renderer. Whitespace around rules
            // and declarations is immaterial, descendant selectors are not.
            tweak_rules: bincode::serialize(&super::CssParser::new(
                extra_css.as_deref().unwrap_or_default()).parse().rules).map_err(io::Error::other)?,
            font_family,
            resources,
        })
    }

    fn id(&self) -> u64 {
        let bytes = bincode::DefaultOptions::new().with_fixint_encoding()
            .serialize(self).expect("layout cache key must serialize");
        hash_bytes(&bytes)
    }
}

pub fn book_cache_dir(library_home: &Path, fingerprint: Fp) -> PathBuf {
    library_home.join(LAYOUT_CACHE_DIRNAME).join(fingerprint.to_string())
}

pub(super) fn legacy_book_cache_dir(library_home: &Path, book_path: &Path) -> PathBuf {
    let hash = hash_bytes(book_path.as_os_str().as_bytes());
    library_home.join(LAYOUT_CACHE_DIRNAME).join(format!("{hash:016x}"))
}

fn path_marker(book_path: &Path) -> String {
    format!(".path-{:016x}", hash_bytes(book_path.as_os_str().as_bytes()))
}

/// Remove every cached version of a book, even if its metadata fingerprint changed.
pub fn remove_book_cache(library_home: &Path, book_path: &Path) -> io::Result<()> {
    let root = library_home.join(LAYOUT_CACHE_DIRNAME);
    let legacy = legacy_book_cache_dir(library_home, book_path);
    let marker = path_marker(book_path);
    let path_bytes = book_path.as_os_str().as_bytes();
    if legacy.exists() { fs::remove_dir_all(legacy)?; }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() &&
            fs::read(entry.path().join(&marker)).ok().as_deref() == Some(path_bytes) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

// A custom TOC can change independently of the layout. Titles and nesting
// don't affect the set of rendered boundaries.
fn toc_hash(toc: &[TocEntry]) -> u64 {
    let mut pending: Vec<_> = toc.iter().collect();
    let mut locations = Vec::new();
    while let Some(entry) = pending.pop() {
        pending.extend(&entry.children);
        locations.push(&entry.location);
    }
    hash_bytes(&bincode::serialize(&locations).expect("serializable TOC locations"))
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes { hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3); }
    hash
}

#[derive(Clone)]
pub(super) struct DiskCache {
    pub directory: PathBuf,
    pub book_path: PathBuf,
    pub book_stamp: FileStamp,
}

pub(super) struct PendingWrite {
    // Keep the reservation until the atomic rename, failure or cancellation.
    pub reservation: Option<Reservation>,
    pub disk: DiskCache,
    pub key: LayoutKey,
    pub index: usize,
    pub spine_path: String,
    pub spine_size: usize,
    pub pages: Arc<Vec<Page>>,
    pub anchors: AnchorOffsets,
    pub content_starts: std::collections::BTreeSet<String>,
}

impl PendingWrite {
    pub(super) fn write(&self) -> io::Result<u64> {
        self.disk.write(&self.key, self.index, &self.spine_path, self.spine_size,
                        &self.pages, &self.anchors, &self.content_starts)
    }
}

fn writer() -> &'static SyncSender<WriterJob> {
    WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<WriterJob>(4);
        std::thread::spawn(move || {
            while let Ok(message) = receiver.recv() {
                let job = match message {
                    WriterJob::Finish(root) => { finish(&root); continue; },
                    WriterJob::Used(disk, id, when, opening) => {
                        if let Err(error) = disk.mark_used(id, when, opening) {
                            eprintln!("Cannot update EPUB cache history: {error}");
                        }
                        continue;
                    },
                    WriterJob::Save(job) => job,
                };
                #[cfg(feature = "prefetch-profiling")]
                let started = std::time::Instant::now();
                let result = job.write();
                match result {
                    Ok(0) => continue, // another writer already published the layout
                    Ok(bytes) => {
                        #[cfg(feature = "prefetch-profiling")]
                        tracing::info!(target: "plato_prefetch", stage = "layout-cache-written",
                            index = job.index, bytes,
                            write_ms = started.elapsed().as_secs_f64() * 1000.0);
                        #[cfg(not(feature = "prefetch-profiling"))]
                        let _ = bytes;
                    },
                    Err(error) => eprintln!("Can't save layout cache for {}: {error}", job.disk.book_path.display()),
                }
            }
        });
        sender
    })
}

pub(super) fn queue_write(mut job: PendingWrite, background: bool) {
    if !background {
        // Only claim submitted foreground writes. A page that never reaches
        // frame submission must not prevent a background pass from finishing.
        job.reservation = Reservation::acquire(job.disk.entry_path(&job.key, job.index), None);
    }
    let job = WriterJob::Save(job);
    if background {
        // Chapter lookahead can produce an entire batch at once.
        if writer().send(job).is_err() { eprintln!("Layout cache writer stopped"); }
    } else if writer().try_send(job).is_err() {
        eprintln!("Layout cache writer busy; skipped one spine.");
    }
}

pub(super) struct LoadedSpine {
    pub pages: Vec<Page>,
    pub anchors: AnchorOffsets,
    pub content_starts: std::collections::BTreeSet<String>,
}

#[derive(Serialize)]
struct SpineRef<'a> {
    key: &'a LayoutKey,
    index: usize,
    spine_path: &'a str,
    spine_size: usize,
    pages: &'a [Page],
    anchors: &'a AnchorOffsets,
    content_starts: &'a std::collections::BTreeSet<String>,
}

#[derive(Deserialize)]
struct SpineOwned {
    key: LayoutKey,
    index: usize,
    spine_path: String,
    spine_size: usize,
    pages: Vec<Page>,
    anchors: AnchorOffsets,
    content_starts: std::collections::BTreeSet<String>,
}

impl DiskCache {
    pub(super) fn new(library_home: &Path, book_path: &Path) -> io::Result<Self> {
        // Library::new creates this file at the FAT32 epoch; match its
        // fingerprint even when a test opens an EPUB before the library.
        let epoch = library_home.join(FAT32_EPOCH_FILENAME).metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(UNIX_EPOCH + Duration::from_secs(315_532_800));
        let fingerprint = book_path.metadata()?.fingerprint(epoch)?;
        let directory = book_cache_dir(library_home, fingerprint);
        let legacy = legacy_book_cache_dir(library_home, book_path);
        if legacy.exists() {
            if directory.exists() { fs::remove_dir_all(&legacy).ok(); }
            else { fs::rename(&legacy, &directory).ok(); }
        }
        if directory.exists() && !directory.join(path_marker(book_path)).exists() {
            fs::write(directory.join(path_marker(book_path)), book_path.as_os_str().as_bytes())?;
        }
        Ok(Self {
            directory,
            book_path: book_path.to_path_buf(),
            book_stamp: FileStamp::read(book_path)?,
        })
    }

    pub(super) fn entry_path(&self, key: &LayoutKey, index: usize) -> PathBuf {
        self.directory.join(format!("{index}-{:016x}.zst", key.id()))
    }

    // A complete index is independent of individual display-list evictions.
    // The filename selects the layout, and the checksum covers both the key and counts.
    fn counts_path(&self, key: &LayoutKey) -> PathBuf {
        self.directory.join(format!("{:016x}.counts", key.id()))
    }

    // Old indexes end after the counts and checksum. New ones insert the
    // effective TOC fingerprint and sorted, zero-based screens before the checksum.
    pub(super) fn read_counts(&self, key: &LayoutKey, len: usize, toc: &[TocEntry]) -> Option<PageIndex> {
        let mut file = File::open(self.counts_path(key)).ok()?;
        let bytes = usize::try_from(file.metadata().ok()?.len()).ok()?;
        let end = len.checked_mul(4)?.checked_add(8)?;
        let extra = bytes.checked_sub(end.checked_add(8)?)?;
        if extra != 0 && (!(8..=4 * 1024 * 1024).contains(&extra) || extra % 4 != 0) {
            return None;
        }
        let mut data = vec![0; bytes];
        std::io::Read::read_exact(&mut file, &mut data).ok()?;
        let (body, check) = data.split_at(bytes - 8);
        if body[..8] != key.id().to_le_bytes() || check != hash_bytes(body).to_le_bytes() {
            return None;
        }
        let decode = |bytes: &[u8]| bytes.chunks_exact(4)
            .map(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize).collect::<Vec<_>>();
        let counts = decode(&body[8..end]);
        if counts.contains(&0) { return None; }
        let total = counts.iter().copied().try_fold(0usize, usize::checked_add)?;
        let chapters = if extra > 0 && body[end..end+8] == toc_hash(toc).to_le_bytes() {
            let starts = decode(&body[end+8..]);
            if starts.last().is_some_and(|&n| n >= total) || starts.windows(2).any(|w| w[0] >= w[1]) {
                return None;
            }
            Some(starts)
        } else { None };
        Some(PageIndex { counts, chapters })
    }

    pub(super) fn write_counts(&self, key: &LayoutKey, index: &PageIndex, toc: &[TocEntry]) -> io::Result<()> {
        let mut data = key.id().to_le_bytes().to_vec();
        for &count in &index.counts {
            data.extend_from_slice(&u32::try_from(count).map_err(io::Error::other)?.to_le_bytes());
        }
        if let Some(starts) = &index.chapters {
            data.extend_from_slice(&toc_hash(toc).to_le_bytes());
            for &screen in starts {
                data.extend_from_slice(&u32::try_from(screen).map_err(io::Error::other)?.to_le_bytes());
            }
        }
        data.extend_from_slice(&hash_bytes(&data).to_le_bytes());
        let mut dirty = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
        if FileStamp::read(&self.book_path)? != self.book_stamp {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "book changed while open"));
        }
        let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = self.directory.join(format!("counts.{}.{seq}.tmp", std::process::id()));
        let result = fs::write(&temp, data).and_then(|_| fs::rename(&temp, self.counts_path(key)));
        if result.is_ok() {
            dirty.insert(self.directory.parent().unwrap().to_owned());
        } else {
            fs::remove_file(temp).ok();
        }
        result
    }

    // On the first pass, other workers may have written some files already.
    // Read only the fixed-int SpineRef prefix through the pages sequence length.
    pub(super) fn read_count(&self, key: &LayoutKey, index: usize, spine: &super::Chunk) -> Option<usize> {
        let file = File::open(self.entry_path(key, index)).ok()?;
        let decoder = zstd::stream::read::Decoder::new(file).ok()?;
        let (stored, i, path, size, pages): (LayoutKey, usize, String, usize, usize) =
            bincode::DefaultOptions::new().with_fixint_encoding().with_limit(MAX_DECODED_BYTES)
                .deserialize_from(decoder).ok()?;
        (stored == *key && i == index && path == spine.path && size == spine.size && pages > 0)
            .then_some(pages)
    }

    pub(super) fn read(&self, key: &LayoutKey, index: usize,
                       spine_path: &str, spine_size: usize) -> Option<LoadedSpine> {
        let path = self.entry_path(key, index);
        let file = File::open(&path).ok()?;
        if file.metadata().ok()?.len() > MAX_SPINE_BYTES {
            fs::remove_file(&path).ok();
            return None;
        }
        let decoder = match zstd::stream::read::Decoder::new(file) {
            Ok(decoder) => decoder,
            Err(_) => { fs::remove_file(&path).ok(); return None; },
        };
        let options = bincode::DefaultOptions::new().with_fixint_encoding().with_limit(MAX_DECODED_BYTES);
        let entry: SpineOwned = match options.deserialize_from(decoder) {
            Ok(entry) => entry,
            Err(_) => { fs::remove_file(path).ok(); return None; },
        };
        if entry.key != *key || entry.index != index || entry.spine_path != spine_path ||
           entry.spine_size != spine_size || entry.pages.is_empty() || entry.pages.iter().any(Vec::is_empty) {
            fs::remove_file(&path).ok();
            return None;
        }
        Some(LoadedSpine { pages: entry.pages, anchors: entry.anchors, content_starts: entry.content_starts })
    }

    pub(super) fn write(&self, key: &LayoutKey, index: usize, spine_path: &str,
                        spine_size: usize, pages: &[Page], anchors: &AnchorOffsets,
                        content_starts: &std::collections::BTreeSet<String>) -> io::Result<u64> {
        let root = self.directory.parent().unwrap();
        let mut dirty = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
        if FileStamp::read(&self.book_path)? != self.book_stamp {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "book changed while open"));
        }
        // A foreground miss can race a background build. The first published
        // entry wins, without paying for a second compression and write.
        let path = self.entry_path(key, index);
        if path.is_file() { return Ok(0); }
        fs::create_dir_all(&self.directory)?;
        // Leave room for a maximum-sized entry and 8 MiB of other writes.
        if available(root)? < MAX_SPINE_BYTES + 8 * 1024 * 1024 {
            dirty.insert(root.to_owned());
            return Err(io::Error::new(io::ErrorKind::StorageFull, "low disk space, skipping layout cache write"));
        }
        self.ensure_marker()?;
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = self.directory.join(format!("{index}.{}.{}.tmp", std::process::id(), sequence));
        let result = (|| {
            let file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
            let mut encoder = zstd::stream::Encoder::new(file, 1)?;
            let entry = SpineRef { key, index, spine_path, spine_size, pages, anchors, content_starts };
            bincode::DefaultOptions::new().with_fixint_encoding().serialize_into(&mut encoder, &entry)
                .map_err(|error| match *error {
                    bincode::ErrorKind::Io(error) => error,
                    other => io::Error::new(io::ErrorKind::InvalidData, other),
                })?;
            encoder.flush()?;
            let file = encoder.finish()?;
            let bytes = file.metadata()?.len();
            if bytes > MAX_SPINE_BYTES {
                return Err(io::Error::new(io::ErrorKind::FileTooLarge, "layout cache entry exceeds size limit"));
            }
            if FileStamp::read(&self.book_path)? != self.book_stamp {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "book changed while cache was written"));
            }
            fs::rename(&temp, &path)?;
            if FileStamp::read(&self.book_path).ok().as_ref() != Some(&self.book_stamp) {
                fs::remove_file(&path).ok();
                return Err(io::Error::new(io::ErrorKind::InvalidData, "book changed after cache was written"));
            }
            dirty.insert(root.to_owned());
            Ok(bytes)
        })();
        if result.is_err() { fs::remove_file(temp).ok(); }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_waiter_and_failed_producer_release_the_entry() {
        let path = PathBuf::from("reservation-test.zst");
        let owner = Reservation::acquire(path.clone(), None).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let entry = path.clone();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            tx.send(Reservation::acquire(entry, Some(&token)).is_none()).unwrap();
        });
        cancel.store(true, Ordering::Relaxed);
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
        handle.join().unwrap();
        assert!(Reservation::acquire(path.clone(), None).is_none());
        drop(owner);
        assert!(Reservation::acquire(path, None).is_some());
    }

    #[test]
    fn layout_key_uses_parsed_rules_and_ignores_font_inventory() {
        let dir = std::env::temp_dir().join(format!("plato-font-inventory-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let key = |css: &str| LayoutKey::new(Path::new("test.epub"),
            FileStamp { len: 42, seconds: 1, nanos: 0 }, (800, 600), 300, 11.0, [2; 4],
            TextAlign::Justify, 1.2, 20, 2.0, false, Some(css.to_owned()),
            Some(("Reader".to_owned(), dir.to_string_lossy().into_owned()))).unwrap();
        let original = key("\np.note { color: red; }\n");
        fs::write(dir.join("Unrelated.ttf"), b"added").unwrap();
        assert_eq!(original, key("p.note{color:red}"));
        assert_ne!(original, key("p .note { color: red; }"));
        assert_ne!(original, key("p.note { color: blue; }"));
        assert_ne!(key(r#"p { font-family: "A B" }"#), key(r#"p { font-family: "AB" }"#));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn budget_is_capped_and_uses_exact_percentage() {
        assert_eq!(budget(0), 0);
        assert_eq!(budget(1000), 330);
        assert_eq!(budget(u64::MAX), 512 * 1024 * 1024);
    }

}
