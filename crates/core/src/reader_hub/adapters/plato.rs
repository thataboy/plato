//! Plato's library seen by the sync: its `Info` built from the manifest, its reading states
//! read back as `LocalDoc`s, a `Plan` applied to it.
//!
//! Calls `adapters::epub` to convert positions: both adapt Plato's own engine.

use super::epub::{to_native, to_protocol};
use crate::document::epub::EpubDocument;
use crate::document::Document;
use crate::library::{Library, VirtualDirs};
use crate::metadata::{Info, ReaderInfo, SimpleStatus};
use crate::reader_hub::domain::file_name;
use crate::reader_hub::domain::types::{LocalDoc, LocalStatus, Plan, Position, Reply, ServerDoc};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The positions last converted or applied, by (document ID, file version):
/// (native offset, protocol position). Spares opening the EPUB while the offset is unchanged,
/// and reads an applied server position back exactly.
pub type Positions = HashMap<(String, String), (usize, Position)>;

pub fn info_from_manifest_document(doc: &ServerDoc) -> Info {
    let mut info = Info {
        title: doc.title.clone(),
        author: if doc.authors.is_empty() { doc.site.clone() } else { doc.authors.join(", ") },
        language: doc.lang.clone(),
        identifier: doc.id.clone(),
        ..Info::default()
    };
    if let Ok(added) = chrono::DateTime::parse_from_rfc3339(&doc.added_at) {
        info.added = added.with_timezone(&chrono::Local).naive_local();
    }
    info.file.path = PathBuf::from(file_name(&doc.id, &doc.file));
    info.file.kind = "epub".to_string();
    info.file.size = doc.file_size;
    info
}

/// `epub`: the document's file, opened only for a position.
pub fn local_doc_from_reader_info(
    doc: &ServerDoc,
    reader: Option<&ReaderInfo>,
    epub: &Path,
    memo: &mut Positions,
) -> LocalDoc {
    let (status, position) = match reader {
        None => (LocalStatus::New, None),
        Some(r) if r.finished => (LocalStatus::Finished, None),
        Some(r) => {
            let (id, version, server) = (&doc.id, &doc.file, &doc.state.position);
            let key = (id.clone(), version.clone());
            let position = match memo.get(&key) {
                Some((offset, pos)) if *offset == r.current_page => Some(pos.clone()),
                _ => {
                    // Byte offsets don't depend on the layout: the default one will do.
                    let pos = EpubDocument::new(epub).ok().and_then(|mut epub| {
                        // Still at the server's position: report it as is, not requantized.
                        if &server.file == version && to_native(&mut epub, server) == Some(r.current_page) {
                            return Some(server.clone());
                        }
                        to_protocol(&mut epub, version, r.current_page)
                    });
                    if let Some(p) = &pos {
                        memo.insert(key, (r.current_page, p.clone()));
                    }
                    pos
                }
            };
            (LocalStatus::Reading, position)
        }
    };
    LocalDoc { id: doc.id.clone(), status, position, open: false }
}

/// The library's entries for the manifest's documents.
pub fn local_docs(lib: &Library, manifest: &Reply, open: Option<&str>, memo: &mut Positions) -> Vec<LocalDoc> {
    manifest
        .documents
        .iter()
        .filter_map(|d| {
            let info = entry(lib, &file_name(&d.id, &d.file))?;
            let mut l = local_doc_from_reader_info(
                d,
                info.reader.as_ref(),
                &lib.home.join(&info.file.path),
                memo,
            );
            l.open = open == Some(d.id.as_str());
            Some(l)
        })
        .collect()
}

/// The reader-hub document stored at `path`, if it is one.
pub fn document_id(lib: &Library, path: &Path) -> Option<String> {
    lib.paths
        .get(path)
        .and_then(|fp| lib.db.get(fp))
        .filter(|info| is_ours(info))
        .map(|info| info.identifier.clone())
}

/// Brings the library in line with the manifest: adds (or updates) the documents whose file is on disk,
/// removes unlisted documents and superseded versions, applies the plan's statuses and
/// positions, shows the manifest's libraries. `open` is left as it is: the reader would
/// overwrite its state on close, and the sync on close brings it in line.
// ponytail: a document opened between the worker's adoption and this call misses its plan
// until the server changes it again; carry the plan over to the close if that bites.
pub fn apply(lib: &mut Library, plan: &Plan, manifest: &Reply, open: Option<&str>, memo: &mut Positions) {
    let ours: Vec<(String, PathBuf, Option<ReaderInfo>)> = lib
        .db
        .values()
        .filter(|info| is_ours(info))
        .map(|info| (info.identifier.clone(), info.file.path.clone(), info.reader.clone()))
        .collect();
    let current: BTreeMap<&str, String> = manifest
        .documents
        .iter()
        .map(|d| (d.id.as_str(), file_name(&d.id, &d.file)))
        .collect();

    for d in &manifest.documents {
        let path = &current[d.id.as_str()];
        let mut info = info_from_manifest_document(d);
        // Already listed, or imported by Plato from the EPUB: the manifest's metadata wins.
        let fp = lib.paths.get(Path::new(path)).copied();
        if let Some(old) = fp.and_then(|fp| lib.db.get_mut(&fp)) {
            if (&old.title, &old.author, &old.language, &old.identifier)
                != (&info.title, &info.author, &info.language, &info.identifier)
            {
                (old.title, old.author, old.language, old.identifier) =
                    (info.title, info.author, info.language, info.identifier);
                lib.has_db_changed = true;
            }
            continue;
        }
        if open == Some(d.id.as_str()) || !lib.home.join(path).exists() {
            continue;
        }
        // ponytail: a new version keeps the old one's offset as is; convert it through the
        // protocol position if re-extracted articles shift text much.
        info.reader = ours.iter().find(|(id, ..)| id == &d.id).and_then(|(.., r)| r.clone());
        lib.add_document(info);
    }

    for (id, path, _) in &ours {
        let keep = match current.get(id.as_str()) {
            None => false,
            // An old version goes once the current one is in.
            Some(now) => now == path || entry(lib, now).is_none(),
        };
        if !keep && open != Some(id.as_str()) {
            if let Err(e) = lib.remove(path) {
                eprintln!("reader-hub: can't remove {}: {:#}", path.display(), e);
            }
        }
    }

    for (id, status) in &plan.apply_status {
        // The reader would overwrite it on close; the domain plans it again then.
        if open != Some(id.as_str()) {
            set_status(lib, manifest, id, *status);
        }
    }

    for (id, pos) in &plan.apply_position {
        if open == Some(id.as_str()) {
            continue;
        }
        let Some(path) = current.get(id.as_str()) else { continue };
        // A new document has no reading state to hold a position.
        let Some(mut reader) = entry(lib, path).and_then(|info| info.reader.clone()) else {
            continue;
        };
        // The shelf's progress is current_page / pages_count, both in bytes for an EPUB.
        let offset = EpubDocument::new(lib.home.join(path))
            .ok()
            .and_then(|mut doc| Some((to_native(&mut doc, pos)?, doc.pages_count())));
        if let Some((offset, pages_count)) = offset {
            reader.current_page = offset;
            reader.pages_count = pages_count;
            lib.sync_reader_info(path, &reader);
            let version = &manifest.documents.iter().find(|d| &d.id == id).unwrap().file;
            memo.insert((id.clone(), version.clone()), (offset, pos.clone()));
        }
    }

    lib.set_virtual_dirs(Some(virtual_dirs(manifest)));
}

/// Sets the status of the manifest's document `id`, if the library holds it.
pub fn set_status(lib: &mut Library, manifest: &Reply, id: &str, status: LocalStatus) {
    let Some(d) = manifest.documents.iter().find(|d| d.id == id) else { return };
    let path = file_name(&d.id, &d.file);
    if entry(lib, &path).is_none() {
        return;
    }
    let status = match status {
        LocalStatus::New => SimpleStatus::New,
        LocalStatus::Reading => SimpleStatus::Reading,
        LocalStatus::Finished => SimpleStatus::Finished,
    };
    lib.set_status(&path, status);
}

/// The manifest's libraries, each listing its documents in rank order.
pub fn virtual_dirs(manifest: &Reply) -> VirtualDirs {
    let order = manifest
        .libraries
        .iter()
        .map(|l| {
            let mut docs: Vec<_> = manifest
                .documents
                .iter()
                .filter_map(|d| d.ranks.get(&l.id).map(|&rank| (rank, file_name(&d.id, &d.file))))
                .collect();
            docs.sort();
            (l.name.clone(), docs.into_iter().map(|(_, p)| PathBuf::from(p)).collect())
        })
        .collect();
    VirtualDirs { order }
}

fn entry<'a>(lib: &'a Library, path: &str) -> Option<&'a Info> {
    lib.paths.get(Path::new(path)).and_then(|fp| lib.db.get(fp))
}

/// Named `<identifier>-<version prefix>.epub`, as the worker stores its downloads.
fn is_ours(info: &Info) -> bool {
    let name = info.file.path.to_string_lossy();
    !info.identifier.is_empty()
        && info.file.path.parent() == Some(Path::new(""))
        && name.starts_with(&format!("{}-", info.identifier))
        && name.ends_with(".epub")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_hub::test_support::{manifest, TempDir};
    use crate::reader_hub::domain::queue::record_local;
    use crate::reader_hub::domain::types::{ClientState, DocState, LocalSnapshot};
    use crate::settings::LibraryMode;
    use chrono::{DateTime, Local};
    use std::fs;

    const ARTICLE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reader_hub/article.epub"
    );


    #[test]
    fn info_from_manifest_document() {
        let m = manifest();
        let info = super::info_from_manifest_document(&m.documents[0]);
        assert_eq!(info.title, "First");
        assert_eq!(info.author, "A");
        assert_eq!(info.identifier, "d1");
        assert_eq!(info.language, "en");
        assert_eq!(info.file.path, PathBuf::from("d1-v1.epub"));
        assert_eq!(info.file.kind, "epub");
        assert_eq!(info.file.size, 1234);
        let added = DateTime::parse_from_rfc3339("2026-11-01T10:00:00Z").unwrap();
        assert_eq!(info.added, added.with_timezone(&Local).naive_local());
        assert!(info.reader.is_none());

        // No author: the site stands in.
        let info = super::info_from_manifest_document(&m.documents[1]);
        assert_eq!(info.author, "example.org");
    }

    #[test]
    fn local_doc_from_reader_info() {
        let path = Path::new(ARTICLE);
        let memo = &mut Positions::new();
        let d1 = &manifest().documents[0];
        let new = super::local_doc_from_reader_info(d1, None, path, memo);
        assert_eq!((new.status, new.position), (LocalStatus::New, None));

        let mut r = ReaderInfo::default();
        r.finished = true;
        let done = super::local_doc_from_reader_info(d1, Some(&r), path, memo);
        assert_eq!((done.status, done.position), (LocalStatus::Finished, None));

        r.finished = false;
        r.current_page = 900;
        let reading = super::local_doc_from_reader_info(d1, Some(&r), path, memo);
        let mut doc = EpubDocument::new(path).unwrap();
        assert_eq!(reading.status, LocalStatus::Reading);
        assert_eq!(reading.position, to_protocol(&mut doc, "v1", 900));
        assert!(reading.position.as_ref().unwrap().fraction > 0.0);
        assert_eq!(reading.id, "d1");
        assert!(!reading.open);

        // Same offset: the EPUB isn't opened again (this path doesn't exist).
        let gone = Path::new("/nonexistent.epub");
        let again = super::local_doc_from_reader_info(d1, Some(&r), gone, memo);
        assert_eq!(again.position, reading.position);
        r.current_page = 901;
        let moved = super::local_doc_from_reader_info(d1, Some(&r), gone, memo);
        assert_eq!(moved.position, None);

        // Nothing memoized yet (after a restart): the offset of the server's position reads
        // back as that position.
        let mut d1 = d1.clone();
        d1.state.position = Position { file: "v1".into(), fraction: 0.5, ..d1.state.position };
        let mut doc = EpubDocument::new(path).unwrap();
        r.current_page = to_native(&mut doc, &d1.state.position).unwrap();
        let fresh = &mut Positions::new();
        let back = super::local_doc_from_reader_info(&d1, Some(&r), path, fresh);
        assert_eq!(back.position, Some(d1.state.position.clone()));
    }

    #[test]
    fn open_document_is_left_as_is() {
        let (_home, mut lib) = library("open");
        let m = manifest();
        for (n, name) in ["d1-v1.epub", "d2-old.epub", "d2-v2.epub"].iter().enumerate() {
            copy(&lib, name, n as u64);
        }
        for (id, name) in [("d1", "d1-v1.epub"), ("d2", "d2-old.epub")] {
            let mut info = super::info_from_manifest_document(&m.documents[0]);
            (info.identifier, info.file.path) = (id.into(), name.into());
            info.reader = Some(ReaderInfo::default());
            lib.add_document(info);
        }
        let pos = Position { spine: 0, ..m.documents[1].state.position.clone() };
        let plan = Plan {
            apply_status: vec![("d1".into(), LocalStatus::Finished)],
            apply_position: vec![("d1".into(), pos)],
            ..Plan::default()
        };
        // The new version comes in once the old one is closed.
        apply(&mut lib, &Plan::default(), &m, Some("d2"), &mut Positions::new());
        assert!(entry(&lib, "d2-v2.epub").is_none());
        assert!(entry(&lib, "d2-old.epub").is_some());
        apply(&mut lib, &plan, &m, Some("d1"), &mut Positions::new());
        let d1 = entry(&lib, "d1-v1.epub").unwrap().reader.clone().unwrap();
        assert_eq!((d1.finished, d1.current_page), (false, 0));
        assert!(entry(&lib, "d2-v2.epub").is_some());
        assert!(entry(&lib, "d2-old.epub").is_none());
    }

    /// Plato fingerprints a file by its size and mtime: makes each copy distinct.
    fn copy(lib: &Library, name: &str, n: u64) {
        fs::copy(ARTICLE, lib.home.join(name)).unwrap();
        let f = fs::File::options().write(true).open(lib.home.join(name)).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(400_000_000 + n)).unwrap();
    }

    fn library(name: &str) -> (TempDir, Library) {
        let home = TempDir::new(&format!("plato-{name}"));
        let lib = Library::new(&home, LibraryMode::Database).unwrap();
        (home, lib)
    }

    #[test]
    fn plan_is_applied_to_the_library() {
        let (_home, mut lib) = library("apply");
        let mut m = manifest();
        m.documents[1].ranks.insert("readeck-unread".into(), 0);
        m.documents[0].ranks.insert("readeck-unread".into(), 1);
        for (n, name) in ["d1-v1.epub", "d2-v2.epub", "gone-v0.epub", "open-v0.epub", "d2-old.epub", "book.epub"].iter().enumerate() {
            copy(&lib, name, n as u64);
        }
        for (id, name) in [("gone", "gone-v0.epub"), ("open", "open-v0.epub"), ("d2", "d2-old.epub")] {
            let mut info = Info::default();
            info.identifier = id.into();
            info.file.path = name.into();
            info.reader = Some(ReaderInfo::default());
            lib.add_document(info);
        }
        // Imported by Plato from the EPUB's own metadata before the sync could add it.
        let mut imported = Info::default();
        imported.identifier = "urn:uuid:x".into();
        imported.title = "From the EPUB".into();
        imported.file.path = "d1-v1.epub".into();
        lib.add_document(imported);
        // Imported by hand: not a reader-hub document.
        let mut book = Info::default();
        book.identifier = "isbn".into();
        book.file.path = "book.epub".into();
        lib.add_document(book);

        let pos = m.documents[1].state.position.clone();
        let pos = crate::reader_hub::domain::types::Position { spine: 0, ..pos };
        let plan = Plan {
            download: vec![("d1".into(), "v1".into()), ("d2".into(), "v2".into())],
            apply_status: vec![("d1".into(), LocalStatus::Finished)],
            apply_position: vec![("d1".into(), pos.clone()), ("d2".into(), pos.clone())],
            ..Plan::default()
        };
        let memo = &mut Positions::new();
        apply(&mut lib, &plan, &m, Some("open"), memo);

        let d1 = entry(&lib, "d1-v1.epub").expect("d1 added");
        assert_eq!(d1.title, "First");
        assert_eq!(d1.simple_status(), SimpleStatus::Finished);
        let mut doc = EpubDocument::new(ARTICLE).unwrap();
        let native = to_native(&mut doc, &pos).unwrap();
        assert_eq!(d1.reader.as_ref().unwrap().current_page, native);
        assert_eq!(d1.reader.as_ref().unwrap().pages_count, doc.pages_count());
        // The new version keeps the old one's reading state, then the server's position.
        let d2 = entry(&lib, "d2-v2.epub").expect("d2 added");
        assert_eq!(d2.simple_status(), SimpleStatus::Reading);
        assert_eq!(d2.reader.as_ref().unwrap().current_page, native);
        assert!(entry(&lib, "d2-old.epub").is_none());
        assert!(!lib.home.join("d2-old.epub").exists());
        assert!(entry(&lib, "gone-v0.epub").is_none());
        assert!(!lib.home.join("gone-v0.epub").exists());
        assert!(entry(&lib, "open-v0.epub").is_some(), "deleted once closed");
        assert!(entry(&lib, "book.epub").is_some());

        lib.sort(crate::metadata::SortMethod::Rank, false);
        let (files, _) = lib.list(lib.home.join("Readeck unread"), None, false);
        let titles: Vec<&str> = files.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Second", "First"]);

        let docs = local_docs(&lib, &m, Some("d2"), memo);
        assert_eq!(docs.len(), 2);
        assert_eq!((docs[0].id.as_str(), docs[0].status), ("d1", LocalStatus::Finished));
        assert_eq!((docs[1].id.as_str(), docs[1].open), ("d2", true));
        // The applied position reads back as the server's, exactly: nothing to send back.
        assert_eq!(docs[1].position, Some(pos.clone()));
        let mut state = ClientState::default();
        state.docs.insert("d2".into(), DocState {
            adopted: Some(m.documents[1].state.clone()),
            last_write_id: String::new(),
            local: LocalSnapshot { status: LocalStatus::Reading, position: Some(pos.clone()) },
            pending_cycle_token: None,
        });
        record_local(&mut state, &docs);
        assert!(state.queue.is_empty(), "{:?}", state.queue);
        assert_eq!(document_id(&lib, Path::new("d2-v2.epub")).as_deref(), Some("d2"));
        assert_eq!(document_id(&lib, Path::new("book.epub")), None);
    }
}
