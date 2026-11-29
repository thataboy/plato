//! Plato's library seen by the sync: its `Info` built from the manifest, its reading states
//! read back as `LocalDoc`s, a `Plan` applied to it.
//!
//! Calls `adapters::epub` to convert positions: both adapt Plato's own engine.

use super::epub::{to_native, to_protocol};
use crate::document::epub::EpubDocument;
use crate::library::{Library, VirtualDirs};
use crate::metadata::{Info, ReaderInfo, SimpleStatus};
use crate::reader_hub::domain::file_name;
use crate::reader_hub::domain::types::{LocalDoc, LocalStatus, Plan, Reply, ServerDoc};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    id: &str,
    version: &str,
    reader: Option<&ReaderInfo>,
    epub: &Path,
) -> LocalDoc {
    let (status, position) = match reader {
        None => (LocalStatus::New, None),
        Some(r) if r.finished => (LocalStatus::Finished, None),
        Some(r) => {
            // Byte offsets don't depend on the layout: the default one will do.
            let position = EpubDocument::new(epub)
                .ok()
                .and_then(|mut doc| to_protocol(&mut doc, version, r.current_page));
            (LocalStatus::Reading, position)
        }
    };
    LocalDoc { id: id.to_string(), status, position, open: false }
}

/// The library's entries for the manifest's documents.
pub fn local_docs(lib: &Library, manifest: &Reply, open: Option<&str>) -> Vec<LocalDoc> {
    manifest
        .documents
        .iter()
        .filter_map(|d| {
            let info = entry(lib, &file_name(&d.id, &d.file))?;
            let mut l = local_doc_from_reader_info(
                &d.id,
                &d.file,
                info.reader.as_ref(),
                &lib.home.join(&info.file.path),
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
/// removes unlisted documents and superseded versions (never `open`, removed once closed),
/// applies the plan's statuses and positions, shows the manifest's libraries.
pub fn apply(lib: &mut Library, plan: &Plan, manifest: &Reply, open: Option<&str>) {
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
            info.reader = old.reader.take();
            info.added = old.added;
            *old = info;
            lib.has_db_changed = true;
            continue;
        }
        if !lib.home.join(path).exists() {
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
        if let Some(path) = current.get(id.as_str()).filter(|p| entry(lib, p).is_some()) {
            let status = match status {
                LocalStatus::New => SimpleStatus::New,
                LocalStatus::Reading => SimpleStatus::Reading,
                LocalStatus::Finished => SimpleStatus::Finished,
            };
            lib.set_status(path, status);
        }
    }

    for (id, pos) in &plan.apply_position {
        let Some(path) = current.get(id.as_str()) else { continue };
        // A new document has no reading state to hold a position.
        let Some(mut reader) = entry(lib, path).and_then(|info| info.reader.clone()) else {
            continue;
        };
        let offset = EpubDocument::new(lib.home.join(path))
            .ok()
            .and_then(|mut doc| to_native(&mut doc, pos));
        if let Some(offset) = offset {
            reader.current_page = offset;
            lib.sync_reader_info(path, &reader);
        }
    }

    lib.set_virtual_dirs(Some(virtual_dirs(manifest)));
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
    use crate::reader_hub::adapters::wire::parse_reply;
    use crate::settings::LibraryMode;
    use chrono::{DateTime, Local};
    use std::fs;

    const MANIFEST: &str = include_str!("../../../tests/fixtures/reader_hub/manifest.json");
    const ARTICLE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reader_hub/article.epub"
    );

    fn manifest() -> Reply {
        parse_reply(MANIFEST.as_bytes()).unwrap()
    }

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
        let new = super::local_doc_from_reader_info("d1", "v1", None, path);
        assert_eq!((new.status, new.position), (LocalStatus::New, None));

        let mut r = ReaderInfo::default();
        r.finished = true;
        let done = super::local_doc_from_reader_info("d1", "v1", Some(&r), path);
        assert_eq!((done.status, done.position), (LocalStatus::Finished, None));

        r.finished = false;
        r.current_page = 900;
        let reading = super::local_doc_from_reader_info("d1", "v1", Some(&r), path);
        let mut doc = EpubDocument::new(path).unwrap();
        assert_eq!(reading.status, LocalStatus::Reading);
        assert_eq!(reading.position, to_protocol(&mut doc, "v1", 900));
        assert!(reading.position.unwrap().fraction > 0.0);
        assert_eq!(reading.id, "d1");
        assert!(!reading.open);
    }

    fn library(name: &str) -> Library {
        let home = std::env::temp_dir().join(format!("reader-hub-plato-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        Library::new(&home, LibraryMode::Database).unwrap()
    }

    #[test]
    fn plan_is_applied_to_the_library() {
        let mut lib = library("apply");
        let mut m = manifest();
        m.documents[1].ranks.insert("readeck-unread".into(), 0);
        m.documents[0].ranks.insert("readeck-unread".into(), 1);
        // Plato fingerprints a file by its size and mtime: make each copy distinct.
        let copy = |name: &str, n: u64| {
            fs::copy(ARTICLE, lib.home.join(name)).unwrap();
            let f = fs::File::options().write(true).open(lib.home.join(name)).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(400_000_000 + n)).unwrap();
        };
        for (n, name) in ["d1-v1.epub", "d2-v2.epub", "gone-v0.epub", "open-v0.epub", "d2-old.epub", "book.epub"].iter().enumerate() {
            copy(name, n as u64);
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
        apply(&mut lib, &plan, &m, Some("open"));

        let d1 = entry(&lib, "d1-v1.epub").expect("d1 added");
        assert_eq!(d1.title, "First");
        assert_eq!(d1.simple_status(), SimpleStatus::Finished);
        let mut doc = EpubDocument::new(ARTICLE).unwrap();
        let native = to_native(&mut doc, &pos).unwrap();
        assert_eq!(d1.reader.as_ref().unwrap().current_page, native);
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

        let docs = local_docs(&lib, &m, Some("d2"));
        assert_eq!(docs.len(), 2);
        assert_eq!((docs[0].id.as_str(), docs[0].status), ("d1", LocalStatus::Finished));
        assert_eq!((docs[1].id.as_str(), docs[1].open), ("d2", true));
        assert_eq!(document_id(&lib, Path::new("d2-v2.epub")).as_deref(), Some("d2"));
        assert_eq!(document_id(&lib, Path::new("book.epub")), None);
        fs::remove_dir_all(&lib.home).unwrap();
    }
}
