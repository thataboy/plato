//! Plato's library seen by the sync: its `Info` built from the manifest, its reading states
//! read back as `NativeDoc`s, a `NativePlan` applied to it.

use crate::library::{Library, VirtualDirs};
use crate::metadata::{Info, ReaderInfo, SimpleStatus};
use crate::reader_hub::domain::file_name;
use crate::reader_hub::domain::types::{LocalStatus, NativeDoc, NativePlan, Reply, ServerDoc};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

pub fn info_from_manifest_document(doc: &ServerDoc) -> Info {
    let mut info = Info {
        title: doc.title.clone(),
        author: if doc.authors.is_empty() { doc.site.clone() } else { doc.authors.join(", ") },
        language: doc.lang.clone(),
        identifier: doc.id.clone(),
        series: doc.series.clone(),
        number: if doc.series_index == 0.0 { String::new() } else { format!("{}", doc.series_index) },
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

/// Plato's reading state of a document, as the sync reads it.
pub fn native_doc(doc: &ServerDoc, reader: Option<&ReaderInfo>) -> NativeDoc {
    let (status, offset) = match reader {
        None => (LocalStatus::New, None),
        Some(r) if r.finished => (LocalStatus::Finished, None),
        Some(r) => (LocalStatus::Reading, Some(r.current_page)),
    };
    NativeDoc { id: doc.id.clone(), version: doc.file.clone(), status, offset }
}

/// The library's entries for the manifest's documents.
pub fn local_docs(lib: &Library, manifest: &Reply) -> Vec<NativeDoc> {
    manifest
        .documents
        .iter()
        .filter_map(|d| Some(native_doc(d, entry(lib, &file_name(&d.id, &d.file))?.reader.as_ref())))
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
// ponytail: a document opened after the worker's last read of `open` (just before adopting)
// and before the UI handles `Applied` (tens to hundreds of ms on a Kobo) has its plan adopted
// but not applied. At close, record_local then reads Plato's pre-plan state as a gesture: a
// mark_unread if the server had gone to read, or a set_position overwriting a foreign
// position. Carry the open document's plan over to its close if that bites.
pub fn apply(lib: &mut Library, plan: &NativePlan, manifest: &Reply, open: Option<&str>) {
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
            if (&old.title, &old.author, &old.language, &old.identifier, &old.series, &old.number)
                != (&info.title, &info.author, &info.language, &info.identifier, &info.series, &info.number)
            {
                (old.title, old.author, old.language, old.identifier, old.series, old.number) =
                    (info.title, info.author, info.language, info.identifier, info.series, info.number);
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

    for (id, offset, pages_count) in &plan.apply_position {
        if open == Some(id.as_str()) {
            continue;
        }
        let Some(path) = current.get(id.as_str()) else { continue };
        // A new document has no reading state to hold a position.
        let Some(mut reader) = entry(lib, path).and_then(|info| info.reader.clone()) else {
            continue;
        };
        reader.current_page = *offset;
        reader.pages_count = *pages_count;
        lib.sync_reader_info(path, &reader);
    }

    lib.set_virtual_dirs(Some(virtual_dirs(manifest)));
}

/// A reader-hub document leaving Finished restarts from the beginning, as its new reading
/// cycle does on the server.
pub fn rewind_if_finished(lib: &mut Library, path: &Path) {
    let Some(fp) = lib.paths.get(path).copied() else { return };
    let info = lib.db.get_mut(&fp).filter(|info| is_ours(info));
    if let Some(r) = info.and_then(|info| info.reader.as_mut()).filter(|r| r.finished) {
        r.current_page = 0;
    }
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

/// The manifest's libraries, each listing its documents in rank order. A library in a known
/// group is `<group>/<library>`, any other `<library>`. Names are made safe for a path, and
/// unique among lone libraries and groups at the top, and among a group's libraries inside it.
pub fn virtual_dirs(manifest: &Reply) -> VirtualDirs {
    // A lone collection keeps its name whatever the order: reserve them before the groups'.
    let mut top = HashSet::new();
    let mut lone = VecDeque::new();
    for l in manifest.libraries.iter().filter(|l| !manifest.groups.iter().any(|g| g.id == l.group)) {
        lone.push_back(unique(safe(&l.name), &mut top));
    }
    // Group ID → (its directory, the names taken in it), from its first library on.
    let mut groups: HashMap<&str, (String, HashSet<String>)> = HashMap::new();
    let order = manifest
        .libraries
        .iter()
        .map(|l| {
            let dir = match manifest.groups.iter().find(|g| g.id == l.group) {
                None => PathBuf::from(lone.pop_front().unwrap()),
                Some(g) => {
                    let (name, taken) = groups
                        .entry(&g.id)
                        .or_insert_with(|| (unique(safe(&g.name), &mut top), HashSet::new()));
                    Path::new(name).join(unique(safe(&l.name), taken))
                }
            };
            let mut docs: Vec<_> = manifest
                .documents
                .iter()
                .filter_map(|d| d.ranks.get(&l.id).map(|&rank| (rank, file_name(&d.id, &d.file))))
                .collect();
            docs.sort();
            (dir, docs.into_iter().map(|(_, p)| PathBuf::from(p)).collect())
        })
        .collect();
    VirtualDirs { order }
}

/// One path component, never a parent, a current directory or a separator: virtual paths never
/// touch the disk, but `Path` would fold `Group/.` and climb out of `Group/..`.
fn safe(name: &str) -> String {
    match name {
        "." => "\u{2024}".to_string(),
        ".." => "\u{2025}".to_string(),
        _ => name.replace('/', "\u{2215}"),
    }
}

/// `name`, or `name (2)`, `name (3)`… the first not yet in `taken`, which it is added to.
fn unique(name: String, taken: &mut HashSet<String>) -> String {
    if taken.insert(name.clone()) {
        return name;
    }
    (2..).map(|n| format!("{name} ({n})")).find(|c| taken.insert(c.clone())).unwrap()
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
    use crate::reader_hub::domain::types::{GroupDef, LibraryDef};
    use crate::reader_hub::test_support::{manifest, TempDir, ARTICLE};
    use crate::settings::LibraryMode;
    use chrono::{DateTime, Local};
    use std::fs;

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

        assert_eq!((&*info.series, &*info.number), ("Arsène Lupin", "2.5"));

        // No author: the site stands in.
        let info = super::info_from_manifest_document(&m.documents[1]);
        assert_eq!(info.author, "example.org");
        assert_eq!((&*info.series, &*info.number), ("", ""));
    }

    /// The fixture's manifest with these groups (id, name) and libraries (id, name, group).
    fn with_libraries(groups: &[(&str, &str)], libraries: &[(&str, &str, &str)]) -> Reply {
        let mut m = manifest();
        m.groups = groups.iter().map(|(id, name)| GroupDef { id: id.to_string(), name: name.to_string() }).collect();
        m.libraries = libraries
            .iter()
            .map(|(id, name, group)| LibraryDef {
                id: id.to_string(),
                name: name.to_string(),
                sources: vec![],
                labels: vec![],
                status: String::new(),
                sort: vec![],
                group: group.to_string(),
            })
            .collect();
        m
    }

    fn dir_paths(m: &Reply) -> Vec<PathBuf> {
        virtual_dirs(m).order.into_iter().map(|(p, _)| p).collect()
    }

    fn paths(ps: &[&str]) -> Vec<PathBuf> {
        ps.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn virtual_dirs_nest_grouped_collections() {
        let m = with_libraries(&[("g", "Auteurs")], &[("readeck", "Readeck", ""), ("g:A", "A", "g"), ("g:B", "B", "g")]);
        assert_eq!(dir_paths(&m), paths(&["Readeck", "Auteurs/A", "Auteurs/B"]));
        assert_eq!(virtual_dirs(&m).order[1].1, paths(&["d1-v1.epub"]));
    }

    #[test]
    fn virtual_dirs_keep_manifest_order() {
        let m = with_libraries(
            &[("g", "Auteurs")],
            &[("z", "Zeta", ""), ("g:B", "B", "g"), ("a", "Alpha", ""), ("g:A", "A", "g")],
        );
        assert_eq!(dir_paths(&m), paths(&["Zeta", "Auteurs/B", "Alpha", "Auteurs/A"]));
    }

    #[test]
    fn virtual_dirs_lone_collection_keeps_its_name() {
        let m = with_libraries(&[("v", "Veille")], &[("v:go", "go", "v"), ("veille", "Veille", "")]);
        assert_eq!(dir_paths(&m), paths(&["Veille (2)/go", "Veille"]));
    }

    #[test]
    fn virtual_dirs_names_are_safe_and_unique() {
        let m = with_libraries(
            &[("v", "Veille")],
            &[("veille", "Veille", ""), ("v:ci/cd", "ci/cd", "v"), ("v:ci/cd2", "ci/cd", "v"), ("v:.", ".", "v"), ("v:..", "..", "v")],
        );
        assert_eq!(dir_paths(&m), paths(&["Veille", "Veille (2)/ci∕cd", "Veille (2)/ci∕cd (2)", "Veille (2)/․", "Veille (2)/‥"]));
    }

    #[test]
    fn virtual_dirs_drop_group_without_collections() {
        // An empty group takes no directory nor name; an unknown group leaves its collection lone.
        let m = with_libraries(&[("e", "Vide")], &[("vide", "Vide", ""), ("x:A", "A", "x")]);
        assert_eq!(dir_paths(&m), paths(&["Vide", "A"]));
    }

    #[test]
    fn apply_updates_series_of_existing_entry() {
        let (_home, mut lib) = library("series");
        let m = manifest();
        copy(&lib, "d1-v1.epub", 0);
        let mut info = super::info_from_manifest_document(&m.documents[0]);
        (info.series, info.number) = (String::new(), String::new());
        lib.add_document(info);
        apply(&mut lib, &NativePlan::default(), &m, None);
        let d1 = entry(&lib, "d1-v1.epub").unwrap();
        assert_eq!((&*d1.series, &*d1.number), ("Arsène Lupin", "2.5"));
    }

    #[test]
    fn native_doc() {
        let d1 = &manifest().documents[0];
        let new = super::native_doc(d1, None);
        assert_eq!((new.status, new.offset), (LocalStatus::New, None));
        let mut r = ReaderInfo::default();
        r.current_page = 900;
        r.finished = true;
        let done = super::native_doc(d1, Some(&r));
        assert_eq!((done.status, done.offset), (LocalStatus::Finished, None));
        r.finished = false;
        let reading = super::native_doc(d1, Some(&r));
        assert_eq!(reading, NativeDoc { id: "d1".into(), version: "v1".into(), status: LocalStatus::Reading, offset: Some(900) });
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
        let plan = NativePlan {
            apply_status: vec![("d1".into(), LocalStatus::Finished)],
            apply_position: vec![("d1".into(), 500, 1000)],
            ..NativePlan::default()
        };
        // The new version comes in once the old one is closed.
        apply(&mut lib, &NativePlan::default(), &m, Some("d2"));
        assert!(entry(&lib, "d2-v2.epub").is_none());
        assert!(entry(&lib, "d2-old.epub").is_some());
        apply(&mut lib, &plan, &m, Some("d1"));
        let d1 = entry(&lib, "d1-v1.epub").unwrap().reader.clone().unwrap();
        assert_eq!((d1.finished, d1.current_page), (false, 0));
        assert!(entry(&lib, "d2-v2.epub").is_some());
        assert!(entry(&lib, "d2-old.epub").is_none());
    }

    #[test]
    fn finished_document_rewinds() {
        let (_home, mut lib) = library("rewind");
        for (n, name) in ["d1-v1.epub", "d2-v2.epub", "book.epub"].iter().enumerate() {
            copy(&lib, name, n as u64);
            let mut info = Info::default();
            info.identifier = name.split('-').next().unwrap().into();
            info.file.path = name.into();
            info.reader = Some(ReaderInfo { current_page: 900, finished: *name != "d2-v2.epub", ..Default::default() });
            lib.add_document(info);
        }
        for name in ["d1-v1.epub", "d2-v2.epub", "book.epub"] {
            rewind_if_finished(&mut lib, Path::new(name));
        }
        let page = |name| entry(&lib, name).unwrap().reader.as_ref().unwrap().current_page;
        assert_eq!(page("d1-v1.epub"), 0);
        // Not finished, or not a reader-hub document: untouched.
        assert_eq!(page("d2-v2.epub"), 900);
        assert_eq!(page("book.epub"), 900);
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

        let plan = NativePlan {
            apply_status: vec![("d1".into(), LocalStatus::Finished)],
            apply_position: vec![("d1".into(), 500, 1000), ("d2".into(), 500, 1000)],
            ..NativePlan::default()
        };
        apply(&mut lib, &plan, &m, Some("open"));

        let d1 = entry(&lib, "d1-v1.epub").expect("d1 added");
        assert_eq!(d1.title, "First");
        assert_eq!(d1.simple_status(), SimpleStatus::Finished);
        let r = d1.reader.as_ref().unwrap();
        assert_eq!((r.current_page, r.pages_count), (500, 1000));
        // The new version keeps the old one's reading state, then the server's position.
        let d2 = entry(&lib, "d2-v2.epub").expect("d2 added");
        assert_eq!(d2.simple_status(), SimpleStatus::Reading);
        assert_eq!(d2.reader.as_ref().unwrap().current_page, 500);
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

        let docs = local_docs(&lib, &m);
        assert_eq!(docs.len(), 2);
        assert_eq!((docs[0].id.as_str(), docs[0].status), ("d1", LocalStatus::Finished));
        assert_eq!(docs[1], NativeDoc { id: "d2".into(), version: "v2".into(), status: LocalStatus::Reading, offset: Some(500) });
        assert_eq!(document_id(&lib, Path::new("d2-v2.epub")).as_deref(), Some("d2"));
        assert_eq!(document_id(&lib, Path::new("book.epub")), None);
    }
}
